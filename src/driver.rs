use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::CString,
    fs, io,
    net::Ipv4Addr,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    ptr::null_mut,
    sync::Arc,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HANDLE, INVALID_HANDLE_VALUE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};
#[derive(Clone, Copy, Default)]
#[repr(C, align(8))]
pub struct Address {
    stamp: i64,
    flags: u32,
    reserved: u32,
    network: [u32; 16],
}
impl Address {
    pub fn inbound(mut self) -> Self {
        self.flags &= !(1 << 17);
        self.flags |= 7 << 21;
        self
    }
}
type Open = unsafe extern "C" fn(*const u8, i32, i16, u64) -> HANDLE;
type Recv = unsafe extern "C" fn(HANDLE, *mut u8, u32, *mut u32, *mut Address) -> i32;
type SendFn = unsafe extern "C" fn(HANDLE, *const u8, u32, *mut u32, *const Address) -> i32;
type Close = unsafe extern "C" fn(HANDLE) -> i32;
type Shutdown = unsafe extern "C" fn(HANDLE, i32) -> i32;
type SetParam = unsafe extern "C" fn(HANDLE, i32, u64) -> i32;
struct Module(usize);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0 as _);
        }
    }
}
pub struct Driver {
    _module: Module,
    handle: usize,
    shutdown: Shutdown,
    send: SendFn,
    close: Close,
    recv: Recv,
}
fn verify(path: &Path, expected: &str) -> io::Result<fs::File> {
    let mut file = fs::OpenOptions::new().read(true).share_mode(1).open(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    if format!("{:X}", hash.finalize()) != expected {
        return Err(io::Error::other("Контрольная сумма WinDivert не совпадает"));
    }
    Ok(file)
}
impl Driver {
    pub fn open(test: bool, server_ip: Ipv4Addr) -> io::Result<Arc<Self>> {
        Self::load(test, false, server_ip)?
            .ok_or_else(|| io::Error::other("WinDivert не загружен"))
    }
    pub fn validate_filter() -> io::Result<()> {
        Self::load(false, true, crate::check::exit_ip()).map(|_| ())
    }
    fn load(test: bool, check_only: bool, server_ip: Ipv4Addr) -> io::Result<Option<Arc<Self>>> {
        let dir = env::current_exe()?.parent().unwrap().to_path_buf();
        let path = dir.join("WinDivert.dll");
        let _d = verify(
            &path,
            "C1E060EE19444A259B2162F8AF0F3FE8C4428A1C6F694DCE20DE194AC8D7D9A2",
        )?;
        let _s = verify(
            &dir.join("WinDivert64.sys"),
            "8DA085332782708D8767BCACE5327A6EC7283C17CFB85E40B03CD2323A90DDC2",
        )?;
        let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: resolve only the pinned x64 library, with the C ABI in windivert.h 2.2.2.
        // Keep the module alive until the last Driver reference is released.
        unsafe {
            let lib = LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if lib.is_null() {
                return Err(io::Error::last_os_error());
            }
            let module = Module(lib as usize);
            macro_rules! sym {
                ($name:literal,$ty:ty) => {{
                    let ptr = GetProcAddress(lib, concat!($name, "\0").as_ptr())
                        .ok_or_else(io::Error::last_os_error)?;
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(ptr)
                }};
            }
            let open = sym!("WinDivertOpen", Open);
            let recv = sym!("WinDivertRecv", Recv);
            let send = sym!("WinDivertSend", SendFn);
            let close = sym!("WinDivertClose", Close);
            let shutdown = sym!("WinDivertShutdown", Shutdown);
            let set_param = sym!("WinDivertSetParam", SetParam);
            let filter_str = if test {
                format!(
                    "outbound and !loopback and ip and (tcp or udp) and ip.DstAddr != {server_ip} and ip.DstAddr < 224.0.0.0 and (ip.DstAddr < 192.168.0.0 or ip.DstAddr > 192.168.255.255) and (ip.DstAddr < 10.0.0.0 or ip.DstAddr > 10.255.255.255) and (ip.DstAddr < 172.16.0.0 or ip.DstAddr > 172.31.255.255) and ip.DstAddr == 1.1.1.1 and (tcp.DstPort == 443 or udp.DstPort == 53)"
                )
            } else {
                format!(
                    "outbound and !loopback and ip and (tcp or udp or (icmp and icmp.Type == 8)) and ip.DstAddr != {server_ip} and ip.DstAddr < 224.0.0.0 and (ip.DstAddr < 192.168.0.0 or ip.DstAddr > 192.168.255.255) and (ip.DstAddr < 10.0.0.0 or ip.DstAddr > 10.255.255.255) and (ip.DstAddr < 172.16.0.0 or ip.DstAddr > 172.31.255.255)"
                )
            };
            let filter = CString::new(filter_str)
                .map_err(|_| io::Error::other("Неверный фильтр WinDivert"))?;
            type Compile =
                unsafe extern "C" fn(*const u8, i32, *mut u8, u32, *mut *const u8, *mut u32) -> i32;
            let compile = sym!("WinDivertHelperCompileFilter", Compile);
            if compile(
                filter.as_ptr().cast(),
                0,
                null_mut(),
                0,
                null_mut(),
                null_mut(),
            ) == 0
            {
                return Err(io::Error::other("Синтаксис фильтра WinDivert не принят"));
            }
            if check_only {
                return Ok(None);
            }
            let h = open(filter.as_ptr().cast(), 0, 0, 0);
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                return Err(io::Error::last_os_error());
            }
            // Large queue capacity absorbs CPU micro-bursts, while 300ms max age prevents stale bufferbloat.
            let _ = set_param(h, 0, 16384); // WINDIVERT_PARAM_QUEUE_LENGTH
            let _ = set_param(h, 1, 300); // WINDIVERT_PARAM_QUEUE_TIME (300ms)
            let _ = set_param(h, 2, 16_777_216); // WINDIVERT_PARAM_QUEUE_SIZE (16MB)
            Ok(Some(Arc::new(Self {
                _module: module,
                shutdown,
                handle: h as usize,
                send,
                close,
                recv,
            })))
        }
    }
    pub fn stop_receiving(&self) -> io::Result<()> {
        // WINDIVERT_SHUTDOWN_RECV leaves the send side open for queued packets.
        if unsafe { (self.shutdown)(self.handle as HANDLE, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    pub fn read(&self, p: &mut [u8]) -> io::Result<(Address, usize)> {
        let mut a = Address::default();
        let mut n = 0;
        if unsafe {
            (self.recv)(
                self.handle as HANDLE,
                p.as_mut_ptr(),
                p.len() as u32,
                &mut n,
                &mut a,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((a, n as usize))
    }
    pub fn write(&self, p: &[u8], a: &Address) -> io::Result<()> {
        if unsafe {
            (self.send)(
                self.handle as HANDLE,
                p.as_ptr(),
                p.len() as u32,
                null_mut(),
                a,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for Driver {
    fn drop(&mut self) {
        unsafe {
            (self.close)(self.handle as HANDLE);
        }
    }
}
