#!/bin/bash
# Multi-user RobRoute 1.1 WireGuard + CAKE QoS installer for Ubuntu VPS.
# Usage: ./install.sh <OWNER_WG_PUBKEY> <SERVER_PUBLIC_IP> [IFACE=ens3] [CAKE_BW=92mbit]
set -euo pipefail
umask 077
client="${1:-}"
server_ip="${2:-}"
iface="${3:-ens3}"
cake_bw="${4:-92mbit}"
[[ "$client" =~ ^[a-zA-Z0-9+/]{43}=$ ]] || { echo "Usage: $0 <OWNER_PUBKEY> <SERVER_IP> [IFACE]" >&2; exit 2; }
[[ "$server_ip" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid SERVER_IP" >&2; exit 2; }
test "$(id -u)" = 0
test "$(cat /proc/sys/net/ipv4/ip_forward)" = 1
command -v wg-quick >/dev/null
test -e "/sys/class/net/$iface"

conf=/etc/wireguard/rrgame.conf
if [[ -f "$conf" ]]; then
    grep -Fxq "PublicKey = $client" "$conf" || exit 3
    wg show rrgame public-key
    exit 0
fi

install -d -m 700 /etc/wireguard /etc/robroute /var/lib/robroute
cat <<EOF > /etc/sysctl.d/99-robroute-gaming.conf
net.core.rmem_max = 8388608
net.core.wmem_max = 8388608
net.netfilter.nf_conntrack_udp_timeout = 60
net.netfilter.nf_conntrack_udp_timeout_stream = 300
EOF
sysctl -p /etc/sysctl.d/99-robroute-gaming.conf >/dev/null || true

temp=$(mktemp /etc/wireguard/.rrgame.XXXXXX)
trap 'rm -f -- "$temp"' EXIT
{
echo '[Interface]'
echo 'Address = 10.77.246.1/24'
echo 'ListenPort = 51843'
echo 'MTU = 1320'
printf 'PrivateKey = '
wg genkey
cat <<EOF
PostUp = nft add rule inet vpsfw input iifname $iface ip daddr $server_ip udp dport 51843 counter accept comment '"robroute-rrgame"'
PostUp = nft add rule inet vpsfw input iifname $iface ip daddr $server_ip udp dport 443 counter accept comment '"robroute-cloak"'
PostUp = nft add rule inet vpsfw input iifname $iface ip daddr $server_ip udp dport 37421 counter accept comment '"robroute-cloak-alt"'
PostDown = nft -a list chain inet vpsfw input | awk '/robroute-rrgame/ {print \$NF}' | xargs -r -n1 nft delete rule inet vpsfw input handle
PostDown = nft -a list chain inet vpsfw input | awk '/robroute-cloak/ {print \$NF}' | xargs -r -n1 nft delete rule inet vpsfw input handle
EOF
echo 'PostUp = iptables -w -N RR_GAME_OUT'
echo 'PostUp = iptables -w -A RR_GAME_OUT -m conntrack --ctstate INVALID -j DROP'
for net in 0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.0.0.0/24 192.168.0.0/16 198.18.0.0/15 224.0.0.0/3; do
    echo "PostUp = iptables -w -A RR_GAME_OUT -d $net -j DROP"
done
echo "PostUp = iptables -w -A RR_GAME_OUT -s 10.77.246.0/24 -o $iface -p udp -j ACCEPT"
echo "PostUp = iptables -w -A RR_GAME_OUT -s 10.77.246.0/24 -o $iface -p tcp -j ACCEPT"
echo "PostUp = iptables -w -A RR_GAME_OUT -s 10.77.246.0/24 -o $iface -p icmp --icmp-type echo-request -m limit --limit 25/sec --limit-burst 50 -j ACCEPT"
echo 'PostUp = iptables -w -A RR_GAME_OUT -j DROP'
echo 'PostUp = iptables -w -I INPUT 1 -i %i -j DROP'
echo 'PostUp = iptables -w -I INPUT 1 -i %i -s 10.77.246.0/24 -d 10.77.246.1 -p icmp --icmp-type echo-request -j ACCEPT'
echo 'PostUp = iptables -w -I FORWARD 1 -o %i -j DROP'
echo "PostUp = iptables -w -I FORWARD 1 -i $iface -o %i -d 10.77.246.0/24 -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT"
echo 'PostUp = iptables -w -I FORWARD 1 -i %i -j RR_GAME_OUT'
echo 'PostUp = iptables -w -I FORWARD 1 -i %i -o %i -j DROP'
echo 'PostUp = iptables -w -t mangle -A FORWARD -i %i -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu'
echo 'PostUp = iptables -w -t mangle -A FORWARD -o %i -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu'
echo 'PostUp = iptables -w -t mangle -A FORWARD -i %i -p udp ! --dport 443 -m length --length 0:512 -j DSCP --set-dscp-class EF'
echo 'PostUp = iptables -w -t mangle -A FORWARD -i %i -p udp ! --dport 443 -m length --length 513:1500 -j DSCP --set-dscp-class AF41'
echo "PostUp = iptables -w -t mangle -A OUTPUT -o $iface -p udp --sport 443 -m length --length 0:600 -j DSCP --set-dscp-class EF"
echo "PostUp = iptables -w -t mangle -A OUTPUT -o $iface -p udp --sport 37421 -m length --length 0:600 -j DSCP --set-dscp-class EF"
echo "PostUp = iptables -w -t mangle -A OUTPUT -o $iface -p udp --sport 51843 -m length --length 0:600 -j DSCP --set-dscp-class EF"
echo "PostUp = tc qdisc replace dev $iface root cake bandwidth $cake_bw diffserv4 triple-isolate nat wash rtt 100ms || true"
echo "PostUp = iptables -w -t nat -A POSTROUTING -o $iface -s 10.77.246.0/24 -j SNAT --to-source $server_ip"
echo "PostDown = tc qdisc replace dev $iface root fq || true"
echo "PostDown = iptables -w -t mangle -D OUTPUT -o $iface -p udp --sport 443 -m length --length 0:600 -j DSCP --set-dscp-class EF || true"
echo "PostDown = iptables -w -t mangle -D OUTPUT -o $iface -p udp --sport 37421 -m length --length 0:600 -j DSCP --set-dscp-class EF || true"
echo "PostDown = iptables -w -t mangle -D OUTPUT -o $iface -p udp --sport 51843 -m length --length 0:600 -j DSCP --set-dscp-class EF || true"
echo 'PostDown = iptables -w -t mangle -D FORWARD -i %i -p udp ! --dport 443 -m length --length 513:1500 -j DSCP --set-dscp-class AF41 || true'
echo 'PostDown = iptables -w -t mangle -D FORWARD -i %i -p udp ! --dport 443 -m length --length 0:512 -j DSCP --set-dscp-class EF || true'
echo "PostDown = iptables -w -t nat -D POSTROUTING -o $iface -s 10.77.246.0/24 -j SNAT --to-source $server_ip"
echo 'PostDown = iptables -w -t mangle -D FORWARD -o %i -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu'
echo 'PostDown = iptables -w -t mangle -D FORWARD -i %i -p tcp --tcp-flags SYN,RST SYN -j TCPMSS --clamp-mss-to-pmtu'
echo 'PostDown = iptables -w -D FORWARD -i %i -o %i -j DROP || true'
echo 'PostDown = iptables -w -D FORWARD -i %i -j RR_GAME_OUT'
echo "PostDown = iptables -w -D FORWARD -i $iface -o %i -d 10.77.246.0/24 -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT"
echo 'PostDown = iptables -w -D FORWARD -o %i -j DROP'
echo 'PostDown = iptables -w -D INPUT -i %i -s 10.77.246.0/24 -d 10.77.246.1 -p icmp --icmp-type echo-request -j ACCEPT'
echo 'PostDown = iptables -w -D INPUT -i %i -j DROP'
echo 'PostDown = iptables -w -F RR_GAME_OUT'
echo 'PostDown = iptables -w -X RR_GAME_OUT'
echo ''
echo '[Peer]'
echo '# Owner'
echo "PublicKey = $client"
echo 'AllowedIPs = 10.77.246.2/32'
} > "$temp"
ln "$temp" "$conf"
systemctl enable --now wg-quick@rrgame >/dev/null
wg show rrgame public-key
