//! PawnIO 服务按需启动，重启系统后驱动不会自己加载，这里在采集之前把它拉起来
use windows_sys::Win32::Foundation::{GetLastError, ERROR_SERVICE_ALREADY_RUNNING};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, StartServiceW,
    SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STATUS,
    SERVICE_RUNNING, SERVICE_START_PENDING,
};
use std::time::{Duration, Instant};

use ml_core::log;

const SERVICE_NAME: &str = "PawnIO";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn ensure_pawnio_running() {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            log::log(&format!(
                "PawnIO 服务管理器打不开，错误码 {}",
                GetLastError()
            ));
            return;
        }
        let name = wide(SERVICE_NAME);
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_START | SERVICE_QUERY_STATUS);
        if svc.is_null() {
            log::log(&format!(
                "PawnIO 服务不存在或无权访问，错误码 {}（驱动没装时依赖它的几项显示 --）",
                GetLastError()
            ));
            CloseServiceHandle(scm);
            return;
        }
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        if QueryServiceStatus(svc, &mut status) != 0 && status.dwCurrentState == SERVICE_RUNNING {
            log::log("PawnIO service running");
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            return;
        }
        if StartServiceW(svc, 0, std::ptr::null()) == 0 {
            let err = GetLastError();
            if err != ERROR_SERVICE_ALREADY_RUNNING {
                log::log(&format!("PawnIO service start failed: 错误码 {err}"));
                CloseServiceHandle(svc);
                CloseServiceHandle(scm);
                return;
            }
        }
        // 等驱动加载完成，最多 15 秒
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut state = status.dwCurrentState;
        while Instant::now() < deadline {
            if QueryServiceStatus(svc, &mut status) != 0 {
                state = status.dwCurrentState;
                if state == SERVICE_RUNNING {
                    break;
                }
                if state != SERVICE_START_PENDING {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        log::log(&format!("PawnIO service started, state={state}"));
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
    }
}
