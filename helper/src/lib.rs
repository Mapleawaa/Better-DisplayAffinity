//! bda_helper.dll —— 被注入目标进程的辅助 DLL。
//!
//! 工作流程：
//! 1. 注入方（主程序）在 `Local\bda_cfg_<pid>` 命名共享内存中写入配置：
//!    魔数 + 目标窗口句柄 + 期望的 affinity 值，并创建 `Local\bda_evt_<pid>` 手动重置事件。
//! 2. 本 DLL 被加载后（DllMain/ATTACH）启动工作线程：打开共享内存，
//!    在本进程内调用 SetWindowDisplayAffinity，回写 result/last_err，触发事件。
//! 3. 随后 FreeLibraryAndExitThread 自卸载（affinity 标记保存在内核中，卸载不影响效果）。
//!
//! 零外部依赖，全部 API 手工声明，保持 DLL 体积最小。

#![cfg(windows)]

use std::sync::atomic::{AtomicIsize, Ordering};

const MAGIC: u32 = 0xBDA0_0001;
const DLL_PROCESS_ATTACH: u32 = 1;
const PAGE_READWRITE: u32 = 4;
const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
const EVENT_MODIFY_STATE: u32 = 0x0002;

#[repr(C)]
struct SharedCfg {
    magic: u32,
    hwnd: u64,
    affinity: u32,
    result: u32,
    last_err: u32,
}

static HSELF: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn CreateFileMappingW(
        hfile: isize,
        attrs: *const u8,
        protect: u32,
        max_high: u32,
        max_low: u32,
        name: *const u16,
    ) -> isize;
    fn MapViewOfFile(h: isize, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut u8;
    fn UnmapViewOfFile(p: *const u8) -> i32;
    fn CloseHandle(h: isize) -> i32;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn SetEvent(h: isize) -> i32;
    fn GetLastError() -> u32;
    fn FreeLibraryAndExitThread(h: isize, code: u32) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowDisplayAffinity(hwnd: isize, affinity: u32) -> i32;
}

/// "Local\bda_cfg_" / "Local\bda_evt_" + 十进制 pid，返回带 0 结尾的 UTF-16。
fn make_name(prefix: &str, pid: u32) -> Vec<u16> {
    let mut v: Vec<u16> = prefix.encode_utf16().collect();
    let mut digits = [0u8; 10];
    let mut n = 0;
    let mut pid = pid;
    loop {
        digits[n] = b'0' + (pid % 10) as u8;
        pid /= 10;
        n += 1;
        if pid == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        v.push(digits[i] as u16);
    }
    v.push(0);
    v
}

unsafe fn work() {
    let pid = GetCurrentProcessId();

    let cfg_name = make_name("Local\\bda_cfg_", pid);
    let map = CreateFileMappingW(
        -1, // INVALID_HANDLE_VALUE：页文件 backed
        std::ptr::null(),
        PAGE_READWRITE,
        0,
        64,
        cfg_name.as_ptr(),
    );
    if map == 0 {
        return;
    }
    let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, 0);
    if view.is_null() {
        CloseHandle(map);
        return;
    }

    let cfg = view as *mut SharedCfg;
    let mut ok: u32 = 0;
    let mut err: u32 = 0;
    if (*cfg).magic == MAGIC {
        let hwnd = (*cfg).hwnd as isize;
        if SetWindowDisplayAffinity(hwnd, (*cfg).affinity) != 0 {
            ok = 1;
        } else {
            err = GetLastError();
        }
    } else {
        err = 0xDEAD_BEEF;
    }
    (*cfg).result = ok;
    (*cfg).last_err = err;

    let evt_name = make_name("Local\\bda_evt_", pid);
    let evt = OpenEventW(EVENT_MODIFY_STATE, 0, evt_name.as_ptr());
    if evt != 0 {
        SetEvent(evt);
        CloseHandle(evt);
    }

    UnmapViewOfFile(view as *const u8);
    CloseHandle(map);

    let h = HSELF.load(Ordering::SeqCst);
    FreeLibraryAndExitThread(h, 0);
}

/// # Safety
/// 仅应在 DLL_PROCESS_ATTACH 时调用一次；`hinst` 必须为本 DLL 的模块句柄。
#[no_mangle]
pub unsafe extern "system" fn DllMain(hinst: isize, reason: u32, _reserved: *mut u8) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        HSELF.store(hinst, Ordering::SeqCst);
        // 在 loader lock 释放后由新线程执行实际工作
        let spawned = std::thread::Builder::new()
            .name("bda-worker".into())
            .spawn(|| unsafe { work() });
        if spawned.is_err() {
            // 极端情况：退化为在 attach 内直接执行
            work();
        }
    }
    1
}
