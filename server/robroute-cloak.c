/*
 * robroute-cloak v4.3 (Low-Latency Zero-Frag Gaming Edition):
 * - epoll + O_NONBLOCK batch drain (BATCH_MAX=16 for smooth 1-vCPU fairness)
 * - 1-2 external UDP listen ports (e.g. "443,37421") with per-slot ext_fd reply affinity
 * - 256 client slots + O(1) hash table + per-IP limit (max 8 slots/IP) + 30s idle wg_fd GC
 * - 2048-slot 8ms burst-spaced Packet Redundancy ("Anti-Loss x2") up to full MTU (1360B WG)
 * - Fast-path dedup AFTER block-0 header check and BEFORE decrypting blocks 1..N (skips ~95% dup crypto)
 * - Inline x86_64 little-endian/rotate macros (fast even under tcc) + zero WAN DSCP EF leak
 * - Secret per-VPS cloak_psk + 8-byte SipHash-2-4 MAC verified BEFORE client slot allocation
 * - SIGUSR1 zero-overhead telemetry dump (rx/tx/dedup/drop counters)
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define MAX_CLIENTS 256
#define HASH_SIZE 1024
#define MAX_PER_IP 8
#define MAX_EXT_FDS 2
#define CLIENT_IDLE_MS 180000ULL
#define SWEEP_INTERVAL_MS 30000ULL
#define DUP_MAX_WG 1360
#define DUP_SLOT_MAX 1408
#define DUP_RING 2048
#define DUP_DELAY_MS 8
#define DUP_BURST 64
#define DUP_REFILL_MS 2 /* ~500 dup pkts/sec cap per client so upload ACK storms cannot starve DUP_RING */
#define MAX_EVENTS 64
#define BATCH_MAX 16

#define ROTL32(v, n) (((uint32_t)(v) << (n)) | ((uint32_t)(v) >> (32 - (n))))
#define ROTL64(v, n) (((uint64_t)(v) << (n)) | ((uint64_t)(v) >> (64 - (n))))

#if defined(__x86_64__) || defined(__i386__)
#define LOAD32_LE(p) (*(const uint32_t *)(const void *)(p))
#define STORE32_LE(p, v) (*(uint32_t *)(void *)(p) = (uint32_t)(v))
#define LOAD64_LE(p) (*(const uint64_t *)(const void *)(p))
#define STORE64_LE(p, v) (*(uint64_t *)(void *)(p) = (uint64_t)(v))
#else
static uint32_t LOAD32_LE(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static void STORE32_LE(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xff); p[1] = (uint8_t)((v >> 8) & 0xff);
    p[2] = (uint8_t)((v >> 16) & 0xff); p[3] = (uint8_t)((v >> 24) & 0xff);
}
static uint64_t LOAD64_LE(const uint8_t *p) {
    return (uint64_t)LOAD32_LE(p) | ((uint64_t)LOAD32_LE(p + 4) << 32);
}
static void STORE64_LE(uint8_t *p, uint64_t v) {
    STORE32_LE(p, (uint32_t)(v & 0xffffffffULL));
    STORE32_LE(p + 4, (uint32_t)(v >> 32));
}
#endif

static volatile sig_atomic_t dump_stats_req = 0;
static void on_sigusr1(int sig) { (void)sig; dump_stats_req = 1; }

static uint64_t now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000L);
}

/* Fast userspace xoshiro256++ PRNG seeded once from /dev/urandom (EINTR-safe) */
static uint64_t prng_s[4];

static void seed_prng(void) {
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0) exit(3);
    uint8_t *dst = (uint8_t *)prng_s;
    size_t got = 0;
    while (got < sizeof(prng_s)) {
        ssize_t n = read(fd, dst + got, sizeof(prng_s) - got);
        if (n < 0) {
            if (errno == EINTR) continue;
            exit(3);
        }
        if (n == 0) exit(3);
        got += (size_t)n;
    }
    close(fd);
}

static uint64_t prng_next(void) {
    uint64_t s03 = prng_s[0] + prng_s[3];
    const uint64_t result = ROTL64(s03, 23) + prng_s[0];
    const uint64_t t = prng_s[1] << 17;
    prng_s[2] ^= prng_s[0];
    prng_s[3] ^= prng_s[1];
    prng_s[1] ^= prng_s[2];
    prng_s[0] ^= prng_s[3];
    prng_s[2] ^= t;
    prng_s[3] = ROTL64(prng_s[3], 45);
    return result;
}

static void fill_rand(uint8_t *dst, size_t len) {
    size_t i = 0;
    while (i + 8 <= len) {
        STORE64_LE(dst + i, prng_next());
        i += 8;
    }
    if (i < len) {
        uint64_t r = prng_next();
        while (i < len) {
            dst[i++] = (uint8_t)(r & 0xff);
            r >>= 8;
        }
    }
}

/* SipHash-2-4 keyed 64-bit MAC (matches src/cloak.rs bit-for-bit) */
#define SIPROUND                                           \
    do {                                                   \
        v0 += v1; v1 = ROTL64(v1, 13); v1 ^= v0;           \
        v0 = ROTL64(v0, 32);                               \
        v2 += v3; v3 = ROTL64(v3, 16); v3 ^= v2;           \
        v0 += v3; v3 = ROTL64(v3, 21); v3 ^= v0;           \
        v2 += v1; v1 = ROTL64(v1, 17); v1 ^= v2;           \
        v2 = ROTL64(v2, 32);                               \
    } while (0)

static uint64_t siphash24(const uint8_t key16[16], const uint8_t *data, size_t len) {
    uint64_t k0 = LOAD64_LE(key16);
    uint64_t k1 = LOAD64_LE(key16 + 8);
    uint64_t v0 = 0x736f6d6570736575ULL ^ k0;
    uint64_t v1 = 0x646f72616e646f6dULL ^ k1;
    uint64_t v2 = 0x6c7967656e657261ULL ^ k0;
    uint64_t v3 = 0x7465646279746573ULL ^ k1;
    const uint8_t *end = data + (len & ~7ULL);
    while (data < end) {
        uint64_t m = LOAD64_LE(data);
        v3 ^= m;
        SIPROUND; SIPROUND;
        v0 ^= m;
        data += 8;
    }
    uint64_t b = ((uint64_t)(len & 0xff)) << 56;
    switch (len & 7) {
        case 7: b |= ((uint64_t)data[6]) << 48; /* fallthrough */
        case 6: b |= ((uint64_t)data[5]) << 40; /* fallthrough */
        case 5: b |= ((uint64_t)data[4]) << 32; /* fallthrough */
        case 4: b |= ((uint64_t)data[3]) << 24; /* fallthrough */
        case 3: b |= ((uint64_t)data[2]) << 16; /* fallthrough */
        case 2: b |= ((uint64_t)data[1]) << 8;  /* fallthrough */
        case 1: b |= ((uint64_t)data[0]);       /* fallthrough */
        default: break;
    }
    v3 ^= b;
    SIPROUND; SIPROUND;
    v0 ^= b;
    v2 ^= 0xff;
    SIPROUND; SIPROUND; SIPROUND; SIPROUND;
    return v0 ^ v1 ^ v2 ^ v3;
}

#define QR(a, b, c, d)                                  \
    do {                                                \
        a += b; d ^= a; d = ROTL32(d, 16);              \
        c += d; b ^= c; b = ROTL32(b, 12);              \
        a += b; d ^= a; d = ROTL32(d, 8);               \
        c += d; b ^= c; b = ROTL32(b, 7);               \
    } while (0)

static void chacha8_block(const uint8_t key[32], const uint8_t nonce[8], uint32_t ctr, uint8_t out[64]) {
    uint32_t s[16] = {
        0x61707865u, 0x3320646eu, 0x79622d32u, 0x6b206574u,
        LOAD32_LE(key + 0),  LOAD32_LE(key + 4),  LOAD32_LE(key + 8),  LOAD32_LE(key + 12),
        LOAD32_LE(key + 16), LOAD32_LE(key + 20), LOAD32_LE(key + 24), LOAD32_LE(key + 28),
        ctr, 0u, LOAD32_LE(nonce + 0), LOAD32_LE(nonce + 4),
    };
    uint32_t x[16];
    memcpy(x, s, sizeof(x));
    for (int i = 0; i < 4; i++) {
        QR(x[0], x[4], x[8],  x[12]);
        QR(x[1], x[5], x[9],  x[13]);
        QR(x[2], x[6], x[10], x[14]);
        QR(x[3], x[7], x[11], x[15]);
        QR(x[0], x[5], x[10], x[15]);
        QR(x[1], x[6], x[11], x[12]);
        QR(x[2], x[7], x[8],  x[13]);
        QR(x[3], x[4], x[9],  x[14]);
    }
    for (int i = 0; i < 16; i++) {
        STORE32_LE(out + i * 4, x[i] + s[i]);
    }
}

static void chacha8_xor_from(const uint8_t key[32], const uint8_t nonce[8], uint32_t ctr, uint8_t *buf, size_t len) {
    uint8_t block[64];
    size_t off = 0;
    while (off < len) {
        chacha8_block(key, nonce, ctr++, block);
        size_t take = len - off;
        if (take > 64) take = 64;
        size_t i = 0;
        while (i + 8 <= take) {
            STORE64_LE(buf + off + i, LOAD64_LE(buf + off + i) ^ LOAD64_LE(block + i));
            i += 8;
        }
        while (i < take) {
            buf[off + i] ^= block[i];
            i++;
        }
        off += take;
    }
}

static int parse_hex32(const char *hex, uint8_t out[32]) {
    if (!hex || strlen(hex) < 64) return -1;
    for (int i = 0; i < 32; i++) {
        unsigned int v = 0;
        if (sscanf(hex + i * 2, "%2x", &v) != 1) return -1;
        out[i] = (uint8_t)v;
    }
    return 0;
}

static int load_key(const char *arg, uint8_t out[32]) {
    char hex[80];
    FILE *f = fopen(arg, "r");
    if (!f) return -1;
    size_t n = fread(hex, 1, 64, f);
    fclose(f);
    if (n < 64) return -1;
    hex[64] = '\0';
    return parse_hex32(hex, out);
}

static int valid_wg(const uint8_t *p, size_t len) {
    return len >= 32 && p[0] >= 1 && p[0] <= 4 && p[1] == 0 && p[2] == 0 && p[3] == 0;
}

struct dedup {
    uint32_t max_seq;
    uint64_t bits[16];
    int init;
};

static void dedup_reset(struct dedup *d) { memset(d, 0, sizeof(*d)); }

static int dedup_check(struct dedup *d, uint32_t seq) {
    if (!d->init) {
        d->init = 1;
        d->max_seq = seq;
        memset(d->bits, 0, sizeof(d->bits));
        uint32_t idx = seq & 1023u;
        d->bits[idx >> 6] |= 1ULL << (idx & 63u);
        return 1;
    }
    int32_t diff = (int32_t)(seq - d->max_seq);
    if (diff > 65536 || diff < -65536) {
        d->max_seq = seq;
        memset(d->bits, 0, sizeof(d->bits));
        uint32_t idx = seq & 1023u;
        d->bits[idx >> 6] |= 1ULL << (idx & 63u);
        return 1;
    }
    if (diff <= -1024) {
        /* Stale packet outside 1024-packet window: drop without resetting max_seq backwards. */
        return 0;
    }
    if (diff > 0) {
        if (diff >= 1024) {
            memset(d->bits, 0, sizeof(d->bits));
        } else {
            for (int32_t step = 1; step <= diff; step++) {
                uint32_t s = d->max_seq + (uint32_t)step;
                uint32_t idx = s & 1023u;
                d->bits[idx >> 6] &= ~(1ULL << (idx & 63u));
            }
        }
        d->max_seq = seq;
        uint32_t idx = seq & 1023u;
        d->bits[idx >> 6] |= 1ULL << (idx & 63u);
        return 1;
    }
    uint32_t idx = seq & 1023u;
    uint64_t mask = 1ULL << (idx & 63u);
    if (d->bits[idx >> 6] & mask) return 0;
    d->bits[idx >> 6] |= mask;
    return 1;
}

/*
 * Wire format v4 (authenticated QUIC 1-RTT lookalike):
 *   [0]       0x40 | rand6
 *   [1..9]    8B random nonce
 *   [9..17]   8B SipHash-2-4 MAC over [0..total] with [9..17] zeroed
 *   [17..19]  2B encrypted meta: 0x8000 | (want_dup ? 0x4000 : 0) | wg_len
 *   [19..23]  4B encrypted seq (u32 BE)
 *   [23..23+wg_len] encrypted WireGuard payload
 *   [23+wg_len..total] random tail padding
 */
static size_t wrap_packet_v4(
    const uint8_t enc_key[32],
    const uint8_t mac_key[16],
    const uint8_t *wg,
    size_t wg_len,
    uint32_t seq,
    uint8_t *out
) {
    uint8_t rnd[74];
    fill_rand(rnd, sizeof(rnd));
    const size_t hdr_len = 23u;
    size_t pad = (wg_len <= 160) ? (16u + (rnd[0] % 48u)) : (size_t)(rnd[0] % 12u);
    if (hdr_len + wg_len + pad > 1392u) {
        pad = (hdr_len + wg_len < 1392u) ? (1392u - hdr_len - wg_len) : 0u;
    }
    out[0] = (uint8_t)(0x40u | (rnd[1] & 0x3fu));
    memcpy(out + 1, rnd + 2, 8);
    uint16_t meta = (uint16_t)((wg_len & 0x0fffu) | 0x8000u);
    out[17] = (uint8_t)((meta >> 8) & 0xff);
    out[18] = (uint8_t)(meta & 0xff);
    out[19] = (uint8_t)((seq >> 24) & 0xff);
    out[20] = (uint8_t)((seq >> 16) & 0xff);
    out[21] = (uint8_t)((seq >> 8) & 0xff);
    out[22] = (uint8_t)(seq & 0xff);
    memcpy(out + hdr_len, wg, wg_len);
    if (pad > 0) {
        memcpy(out + hdr_len + wg_len, rnd + 10, pad);
    }
    chacha8_xor_from(enc_key, out + 1, 0, out + 17, 6u + wg_len);
    size_t total = hdr_len + wg_len + pad;
    memset(out + 9, 0, 8);
    uint64_t tag = siphash24(mac_key, out, total);
    STORE64_LE(out + 9, tag);
    return total;
}

/*
 * Stage 1 unwrap: verifies 64-bit keyed MAC and decrypts ONLY ChaCha8 block 0 (64 bytes),
 * validating meta, wg_len, and WireGuard 4-byte header BEFORE client allocation or dedup!
 * Stage 2 (`chacha8_xor_from` blocks 1..N) runs ONLY after dedup accepts the packet.
 */
static int unwrap_hdr_v4(
    const uint8_t enc_key[32],
    const uint8_t mac_key[16],
    uint8_t *buf,
    size_t len,
    size_t *out_len,
    int *out_want_dup,
    uint32_t *out_seq
) {
    if (len < 55 || len > 2048 || (buf[0] & 0xc0u) != 0x40u) return -1;
    uint64_t got_tag = LOAD64_LE(buf + 9);
    memset(buf + 9, 0, 8);
    uint64_t exp_tag = siphash24(mac_key, buf, len);
    if (got_tag != exp_tag) return -1;

    uint8_t b0[64];
    chacha8_block(enc_key, buf + 1, 0, b0);
    uint16_t meta = (uint16_t)(((uint16_t)(buf[17] ^ b0[0]) << 8) | (uint16_t)(buf[18] ^ b0[1]));
    if ((meta & 0x8000u) == 0) return -1;
    int want_dup = (meta & 0x4000u) != 0;
    size_t wg_len = (size_t)(meta & 0x0fffu);
    if (wg_len < 32 || 23u + wg_len > len || len - (23u + wg_len) > 96u) return -1;

    size_t enc_len = 6u + wg_len;
    size_t first = (enc_len < 64u) ? enc_len : 64u;
    size_t i = 0;
    while (i + 8 <= first) {
        STORE64_LE(buf + 17 + i, LOAD64_LE(buf + 17 + i) ^ LOAD64_LE(b0 + i));
        i += 8;
    }
    while (i < first) {
        buf[17 + i] ^= b0[i];
        i++;
    }
    if (!valid_wg(buf + 23, wg_len)) return -1;
    *out_seq = ((uint32_t)buf[19] << 24)
             | ((uint32_t)buf[20] << 16)
             | ((uint32_t)buf[21] << 8)
             | (uint32_t)buf[22];
    *out_len = wg_len;
    *out_want_dup = want_dup;
    return 0;
}

struct client_slot {
    int used;
    int wg_fd;
    int ext_fd;
    struct sockaddr_in ext_addr;
    int want_dup;
    uint32_t tx_seq;
    uint64_t last_seen;
    uint64_t dup_last_ms;
    int dup_tokens;
    struct dedup rx_dedup;
};

struct dup_slot {
    uint64_t due_ms;
    int ext_fd;
    struct sockaddr_in dst;
    uint16_t len;
    uint8_t data[DUP_SLOT_MAX];
};

static struct client_slot slots[MAX_CLIENTS];
static int hash_tab[HASH_SIZE]; /* -1 = empty, >=0 = slot index */

static uint32_t addr_hash(uint32_t ip, uint16_t port, int ext_fd) {
    uint64_t x = ((uint64_t)ip << 20) ^ ((uint64_t)port << 4) ^ (uint64_t)(uint32_t)ext_fd;
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdULL;
    x ^= x >> 33;
    return (uint32_t)(x & (HASH_SIZE - 1));
}

static void hash_rebuild(void) {
    for (int i = 0; i < HASH_SIZE; i++) hash_tab[i] = -1;
    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (!slots[i].used) continue;
        uint32_t h = addr_hash(slots[i].ext_addr.sin_addr.s_addr, slots[i].ext_addr.sin_port, slots[i].ext_fd);
        while (hash_tab[h] >= 0) h = (h + 1) & (HASH_SIZE - 1);
        hash_tab[h] = i;
    }
}

static int hash_find(uint32_t ip, uint16_t port, int ext_fd) {
    uint32_t h = addr_hash(ip, port, ext_fd);
    for (int probe = 0; probe < HASH_SIZE; probe++) {
        int idx = hash_tab[h];
        if (idx == -1) return -1;
        if (idx >= 0 && slots[idx].used
            && slots[idx].ext_fd == ext_fd
            && slots[idx].ext_addr.sin_addr.s_addr == ip
            && slots[idx].ext_addr.sin_port == port) {
            return idx;
        }
        h = (h + 1) & (HASH_SIZE - 1);
    }
    return -1;
}

static void set_nonblock(int fd) {
    int flags = fcntl(fd, F_GETFL, 0);
    if (flags >= 0) fcntl(fd, F_SETFL, flags | O_NONBLOCK);
}

static int open_ext_sock(int listen_port) {
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) return -1;
    set_nonblock(fd);
    int rcvbuf = 4 * 1024 * 1024;
    setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &rcvbuf, sizeof(rcvbuf));
    setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &rcvbuf, sizeof(rcvbuf));
    /* Leave IP_TOS at 0 (CS0) on WAN; iptables mangle 0:600->EF + CAKE wash handles internal QoS cleanly. */
#ifdef IP_MTU_DISCOVER
    int pmtu = IP_PMTUDISC_DONT;
    setsockopt(fd, IPPROTO_IP, IP_MTU_DISCOVER, &pmtu, sizeof(pmtu));
#endif
    struct sockaddr_in ext_addr;
    memset(&ext_addr, 0, sizeof(ext_addr));
    ext_addr.sin_family = AF_INET;
    ext_addr.sin_addr.s_addr = htonl(INADDR_ANY);
    ext_addr.sin_port = htons((uint16_t)listen_port);
    if (bind(fd, (struct sockaddr *)&ext_addr, sizeof(ext_addr)) < 0) {
        perror("bind");
        close(fd);
        return -1;
    }
    return fd;
}

static int open_wg_sock(int wg_port) {
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    if (fd < 0) return -1;
    set_nonblock(fd);
    int sz = 1024 * 1024;
    setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &sz, sizeof(sz));
    setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &sz, sizeof(sz));
    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = htons((uint16_t)wg_port);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static void free_slot(int epfd, int idx) {
    if (slots[idx].used && slots[idx].wg_fd >= 0) {
        epoll_ctl(epfd, EPOLL_CTL_DEL, slots[idx].wg_fd, NULL);
        close(slots[idx].wg_fd);
    }
    slots[idx].used = 0;
    slots[idx].wg_fd = -1;
    slots[idx].ext_fd = -1;
}

static void sweep_idle_slots(int epfd, uint64_t now) {
    int freed = 0;
    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (slots[i].used && now > slots[i].last_seen && (now - slots[i].last_seen) > CLIENT_IDLE_MS) {
            free_slot(epfd, i);
            freed = 1;
        }
    }
    if (freed) hash_rebuild();
}

static int find_or_alloc_client(int epfd, int ext_fd, const struct sockaddr_in *from, int wg_port, uint64_t now) {
    uint32_t ip = from->sin_addr.s_addr;
    uint16_t port = from->sin_port;
    int hit = hash_find(ip, port, ext_fd);
    if (hit >= 0) {
        slots[hit].last_seen = now;
        return hit;
    }

    int free_idx = -1;
    int oldest_idx = -1;
    uint64_t oldest_ts = UINT64_MAX;
    int per_ip_cnt = 0;
    int oldest_same_ip = -1;
    uint64_t oldest_same_ip_ts = UINT64_MAX;

    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (slots[i].used) {
            if (now > slots[i].last_seen && (now - slots[i].last_seen) > CLIENT_IDLE_MS) {
                free_slot(epfd, i);
                if (free_idx < 0) free_idx = i;
                continue;
            }
            if (slots[i].ext_addr.sin_addr.s_addr == ip) {
                per_ip_cnt++;
                if (slots[i].last_seen < oldest_same_ip_ts) {
                    oldest_same_ip_ts = slots[i].last_seen;
                    oldest_same_ip = i;
                }
            }
            if (slots[i].last_seen < oldest_ts) {
                oldest_ts = slots[i].last_seen;
                oldest_idx = i;
            }
        } else if (free_idx < 0) {
            free_idx = i;
        }
    }

    int idx;
    if (per_ip_cnt >= MAX_PER_IP && oldest_same_ip >= 0) {
        idx = oldest_same_ip;
        free_slot(epfd, idx);
    } else if (free_idx >= 0) {
        idx = free_idx;
    } else if (oldest_idx >= 0) {
        idx = oldest_idx;
        free_slot(epfd, idx);
    } else {
        return -1;
    }

    int fd = open_wg_sock(wg_port);
    if (fd < 0) return -1;
    struct epoll_event ev;
    ev.events = EPOLLIN;
    ev.data.u32 = (uint32_t)(idx + 16); /* tags 0..15 reserved for ext_fds */
    if (epoll_ctl(epfd, EPOLL_CTL_ADD, fd, &ev) < 0) {
        close(fd);
        return -1;
    }
    slots[idx].used = 1;
    slots[idx].wg_fd = fd;
    slots[idx].ext_fd = ext_fd;
    slots[idx].ext_addr = *from;
    slots[idx].want_dup = 0;
    slots[idx].tx_seq = (uint32_t)prng_next();
    slots[idx].last_seen = now;
    slots[idx].dup_last_ms = now;
    slots[idx].dup_tokens = DUP_BURST;
    dedup_reset(&slots[idx].rx_dedup);
    hash_rebuild();
    return idx;
}

int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "Usage: %s <port[,port2]> <wg_port> <key_file>\n", argv[0]);
        return 2;
    }
    int listen_ports[MAX_EXT_FDS];
    int n_ports = 0;
    const char *pstr = argv[1];
    while (*pstr && n_ports < MAX_EXT_FDS) {
        int pt = atoi(pstr);
        if (pt <= 0 || pt > 65535) {
            fprintf(stderr, "Invalid listen port\n");
            return 2;
        }
        listen_ports[n_ports++] = pt;
        const char *comma = strchr(pstr, ',');
        if (!comma) break;
        pstr = comma + 1;
    }
    int wg_port = atoi(argv[2]);
    uint8_t enc_key[32];
    if (n_ports == 0 || wg_port <= 0 || load_key(argv[3], enc_key) != 0) {
        fprintf(stderr, "Invalid arguments\n");
        return 2;
    }

    uint8_t mac_key[16];
    uint8_t mac_nonce[8] = { 'R','R','M','A','C','v','4','!' };
    uint8_t mac_blk[64];
    chacha8_block(enc_key, mac_nonce, 0xffffffffu, mac_blk);
    memcpy(mac_key, mac_blk, 16);

    seed_prng();
    signal(SIGUSR1, on_sigusr1);

    int epfd = epoll_create1(0);
    if (epfd < 0) return 6;

    int ext_fds[MAX_EXT_FDS];
    for (int i = 0; i < n_ports; i++) {
        ext_fds[i] = open_ext_sock(listen_ports[i]);
        if (ext_fds[i] < 0) return 4 + i;
        struct epoll_event ev;
        ev.events = EPOLLIN;
        ev.data.u32 = (uint32_t)i;
        if (epoll_ctl(epfd, EPOLL_CTL_ADD, ext_fds[i], &ev) < 0) return 7;
    }

    for (int i = 0; i < MAX_CLIENTS; i++) {
        slots[i].used = 0;
        slots[i].wg_fd = -1;
        slots[i].ext_fd = -1;
    }
    hash_rebuild();

    static struct dup_slot dup_q[DUP_RING];
    size_t dup_head = 0, dup_tail = 0, dup_count = 0;
    uint64_t last_sweep = now_ms();

    uint64_t st_rx_ok = 0, st_rx_dedup = 0, st_rx_bad = 0;
    uint64_t st_tx_ok = 0, st_dup_sent = 0, st_tx_err = 0, st_wg_err = 0;

    uint8_t buf[2048];
    uint8_t out[2048];
    struct epoll_event events[MAX_EVENTS];

    for (;;) {
        int timeout = (int)SWEEP_INTERVAL_MS;
        if (dup_count > 0) {
            uint64_t now = now_ms();
            if (dup_q[dup_head].due_ms <= now) {
                timeout = 0;
            } else {
                uint64_t diff = dup_q[dup_head].due_ms - now;
                timeout = (diff > 50) ? 50 : (int)diff;
            }
        }
        int nev = epoll_wait(epfd, events, MAX_EVENTS, timeout);
        if (nev < 0) {
            if (errno == EINTR) {
                if (dump_stats_req) {
                    dump_stats_req = 0;
                    int active = 0;
                    for (int i = 0; i < MAX_CLIENTS; i++) active += slots[i].used;
                    fprintf(stderr, "cloak_stats slots=%d rx_ok=%llu rx_dedup=%llu rx_bad=%llu tx_ok=%llu dup_sent=%llu tx_err=%llu wg_err=%llu\n",
                            active,
                            (unsigned long long)st_rx_ok, (unsigned long long)st_rx_dedup,
                            (unsigned long long)st_rx_bad, (unsigned long long)st_tx_ok,
                            (unsigned long long)st_dup_sent, (unsigned long long)st_tx_err,
                            (unsigned long long)st_wg_err);
                    fflush(stderr);
                }
                continue;
            }
            break;
        }
        uint64_t now = now_ms();
        for (int e = 0; e < nev; e++) {
            uint32_t tag = events[e].data.u32;
            if (tag < (uint32_t)n_ports) {
                int cur_ext_fd = ext_fds[tag];
                for (int b = 0; b < BATCH_MAX; b++) {
                    struct sockaddr_in from;
                    socklen_t flen = sizeof(from);
                    ssize_t n = recvfrom(cur_ext_fd, buf, sizeof(buf), 0, (struct sockaddr *)&from, &flen);
                    if (n <= 0) break;
                    size_t wg_len = 0;
                    int want_dup = 0;
                    uint32_t seq = 0;
                    if (unwrap_hdr_v4(enc_key, mac_key, buf, (size_t)n, &wg_len, &want_dup, &seq) == 0) {
                        int idx = find_or_alloc_client(epfd, cur_ext_fd, &from, wg_port, now);
                        if (idx >= 0) {
                            slots[idx].want_dup = want_dup;
                            if (dedup_check(&slots[idx].rx_dedup, seq)) {
                                size_t enc_len = 6u + wg_len;
                                if (enc_len > 64u) {
                                    chacha8_xor_from(enc_key, buf + 1, 1, buf + 17 + 64, enc_len - 64u);
                                }
                                if (send(slots[idx].wg_fd, buf + 23, wg_len, 0) < 0) {
                                    st_wg_err++;
                                } else {
                                    st_rx_ok++;
                                }
                            } else {
                                st_rx_dedup++;
                            }
                        }
                    } else {
                        st_rx_bad++;
                    }
                }
            } else {
                int idx = (int)(tag - 16);
                if (idx < 0 || idx >= MAX_CLIENTS || !slots[idx].used) continue;
                now = now_ms();
                for (int b = 0; b < BATCH_MAX; b++) {
                    ssize_t n = recv(slots[idx].wg_fd, buf, sizeof(buf) - 128, 0);
                    if (n <= 0) break;
                    if (!valid_wg(buf, (size_t)n)) continue;
                    slots[idx].last_seen = now;
                    uint32_t seq = ++slots[idx].tx_seq;
                    size_t wlen = wrap_packet_v4(enc_key, mac_key, buf, (size_t)n, seq, out);
                    if (sendto(slots[idx].ext_fd, out, wlen, 0,
                               (struct sockaddr *)&slots[idx].ext_addr, sizeof(slots[idx].ext_addr)) < 0) {
                        st_tx_err++;
                    } else {
                        st_tx_ok++;
                    }
                    int is_handshake = ((size_t)n <= 160u && buf[0] >= 1u && buf[0] <= 3u);
                    int allow_dup = is_handshake;
                    if (!allow_dup && slots[idx].want_dup && (size_t)n <= DUP_MAX_WG) {
                        if (now > slots[idx].dup_last_ms) {
                            uint64_t add = (now - slots[idx].dup_last_ms) / DUP_REFILL_MS;
                            if (add > 0) {
                                int t = slots[idx].dup_tokens + (int)(add > DUP_BURST ? DUP_BURST : add);
                                slots[idx].dup_tokens = (t > DUP_BURST) ? DUP_BURST : t;
                                slots[idx].dup_last_ms += add * DUP_REFILL_MS;
                            }
                        }
                        if (slots[idx].dup_tokens > 0) {
                            slots[idx].dup_tokens--;
                            allow_dup = 1;
                        }
                    }
                    if (allow_dup && (size_t)n <= DUP_MAX_WG) {
                        size_t wlen2 = wrap_packet_v4(enc_key, mac_key, buf, (size_t)n, seq, out);
                        if (wlen2 <= sizeof(dup_q[0].data)) {
                            if (dup_count == DUP_RING) {
                                if (sendto(dup_q[dup_head].ext_fd, dup_q[dup_head].data, dup_q[dup_head].len, 0,
                                           (struct sockaddr *)&dup_q[dup_head].dst, sizeof(dup_q[dup_head].dst)) < 0) {
                                    st_tx_err++;
                                } else {
                                    st_dup_sent++;
                                }
                                dup_head = (dup_head + 1) % DUP_RING;
                                dup_count--;
                            }
                            dup_q[dup_tail].due_ms = now + DUP_DELAY_MS;
                            dup_q[dup_tail].ext_fd = slots[idx].ext_fd;
                            dup_q[dup_tail].dst = slots[idx].ext_addr;
                            dup_q[dup_tail].len = (uint16_t)wlen2;
                            memcpy(dup_q[dup_tail].data, out, wlen2);
                            dup_tail = (dup_tail + 1) % DUP_RING;
                            dup_count++;
                        }
                    }
                }
            }
        }
        if (dup_count > 0) {
            now = now_ms();
            while (dup_count > 0 && dup_q[dup_head].due_ms <= now) {
                if (sendto(dup_q[dup_head].ext_fd, dup_q[dup_head].data, dup_q[dup_head].len, 0,
                           (struct sockaddr *)&dup_q[dup_head].dst, sizeof(dup_q[dup_head].dst)) < 0) {
                    st_tx_err++;
                } else {
                    st_dup_sent++;
                }
                dup_head = (dup_head + 1) % DUP_RING;
                dup_count--;
            }
        }
        if (now > last_sweep && (now - last_sweep) >= SWEEP_INTERVAL_MS) {
            sweep_idle_slots(epfd, now);
            last_sweep = now;
        }
    }
    return 0;
}
