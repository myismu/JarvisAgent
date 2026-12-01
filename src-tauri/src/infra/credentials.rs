//! # infra/credentials.rs — 操作系统原生安全凭据库封装
//!
//! 统一封装敏感令牌（如 GitHub OAuth `access_token` / `refresh_token`）的操作系统级加密持久化：
//! - Windows：通过 Win32 `Advapi32.dll` 原生调用 Windows 凭据管理器（`CredWriteW` / `CredReadW` / `CredDeleteW`）
//! - macOS：通过原生 `security` 工具读写系统 Keychain
//! - Linux：通过原生 `secret-tool` 读写 Secret Service
//!
//! ## Key Exports
//! - `save_secret()`: 将敏感文本加密写入操作系统凭据库
//! - `load_secret()`: 从操作系统凭据库读取敏感文本（不存在时返回 `Ok(None)`）
//! - `delete_secret()`: 从操作系统凭据库彻底删除指定凭据（幂等）
//!
//! ## Constraints
//! - 敏感令牌禁止写入普通 JSON / SQLite，也禁止打印到日志
//! - Windows 凭据管理器单条凭据最大 2560 字节（`CRED_MAX_CREDENTIAL_BLOB_SIZE`）

/// Windows 凭据管理器单条凭据内容字节上限（官方常量 `CRED_MAX_CREDENTIAL_BLOB_SIZE = 5 * 512`）
const MAX_SECRET_BYTES: usize = 2560;

/// 构造统一命名空间的凭据目标名（避免与系统其他软件凭据冲突）
fn make_target_name(service: &str, account: &str) -> String {
    format!("JarvisAgent:{}:{}", service, account)
}

/// 将敏感文本写入操作系统原生凭据库（已存在时原子覆盖）
pub fn save_secret(service: &str, account: &str, secret: &str) -> Result<(), String> {
    if secret.len() > MAX_SECRET_BYTES {
        return Err(format!(
            "凭据内容超出安全存储上限（{} > {} 字节）",
            secret.len(),
            MAX_SECRET_BYTES
        ));
    }
    platform::save_secret(&make_target_name(service, account), account, secret)
}

/// 从操作系统原生凭据库读取敏感文本；未找到时返回 `Ok(None)`
pub fn load_secret(service: &str, account: &str) -> Result<Option<String>, String> {
    platform::load_secret(&make_target_name(service, account), account)
}

/// 从操作系统原生凭据库删除指定凭据（凭据原本不存在时视为成功）
pub fn delete_secret(service: &str, account: &str) -> Result<(), String> {
    platform::delete_secret(&make_target_name(service, account), account)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;

    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    /// 对应 Win32 SDK `wincred.h` 中的 `CREDENTIALW` 结构（必须保持严格 C ABI 布局）
    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "Advapi32")]
    extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            cred_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn save_secret(target: &str, account: &str, secret: &str) -> Result<(), String> {
        let mut target_w = to_wide_null(target);
        let mut user_w = to_wide_null(account);
        let mut comment_w = to_wide_null("JarvisAgent encrypted credential");
        let mut blob = secret.as_bytes().to_vec();

        let cred = CredentialW {
            flags: 0,
            cred_type: CRED_TYPE_GENERIC,
            target_name: target_w.as_mut_ptr(),
            comment: comment_w.as_mut_ptr(),
            last_written: FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            credential_blob_size: blob.len() as u32,
            credential_blob: blob.as_mut_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null_mut(),
            target_alias: ptr::null_mut(),
            user_name: user_w.as_mut_ptr(),
        };

        // SAFETY: 所有指针在 CredWriteW 同步调用期间保持有效且以 NUL 结尾
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!("写入 Windows 凭据管理器失败：{}", err));
        }
        Ok(())
    }

    pub fn load_secret(target: &str, _account: &str) -> Result<Option<String>, String> {
        let target_w = to_wide_null(target);
        let mut raw_ptr: *mut CredentialW = ptr::null_mut();

        // SAFETY: raw_ptr 仅在 CredReadW 返回非 0 时被赋值，并在拷贝后立即调用 CredFree 释放
        let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw_ptr) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(None);
            }
            return Err(format!("读取 Windows 凭据管理器失败：{}", err));
        }

        let result = unsafe {
            let cred = &*raw_ptr;
            let bytes = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize)
                    .to_vec()
            };
            CredFree(raw_ptr as *mut c_void);
            bytes
        };

        String::from_utf8(result)
            .map(Some)
            .map_err(|e| format!("凭据内容 UTF-8 解码失败：{}", e))
    }

    pub fn delete_secret(target: &str, _account: &str) -> Result<(), String> {
        let target_w = to_wide_null(target);
        // SAFETY: target_w 以 NUL 结尾且在同步调用期间有效
        let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                return Ok(());
            }
            return Err(format!("删除 Windows 凭据管理器条目失败：{}", err));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::process::Command;

    pub fn save_secret(target: &str, account: &str, secret: &str) -> Result<(), String> {
        let status = Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                target,
                "-a",
                account,
                "-w",
                secret,
            ])
            .status()
            .map_err(|e| format!("调用 macOS Keychain 失败：{}", e))?;
        if !status.success() {
            return Err("写入 macOS Keychain 失败".to_string());
        }
        Ok(())
    }

    pub fn load_secret(target: &str, account: &str) -> Result<Option<String>, String> {
        let out = Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", target, "-a", account, "-w"])
            .output()
            .map_err(|e| format!("读取 macOS Keychain 失败：{}", e))?;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            return Ok(Some(text));
        }
        if out.status.code() == Some(44) {
            return Ok(None);
        }
        Err(format!(
            "读取 macOS Keychain 失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }

    pub fn delete_secret(target: &str, account: &str) -> Result<(), String> {
        let out = Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", target, "-a", account])
            .output()
            .map_err(|e| format!("删除 macOS Keychain 凭据失败：{}", e))?;
        if out.status.success() || out.status.code() == Some(44) {
            return Ok(());
        }
        Err(format!(
            "删除 macOS Keychain 凭据失败：{}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
mod platform {
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub fn save_secret(target: &str, account: &str, secret: &str) -> Result<(), String> {
        let mut child = Command::new("secret-tool")
            .args([
                "store", "--label", target, "service", target, "account", account,
            ])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("调用系统凭据服务 secret-tool 失败：{}", e))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(secret.as_bytes())
                .map_err(|e| format!("写入 secret-tool 失败：{}", e))?;
        }
        let status = child
            .wait()
            .map_err(|e| format!("等待 secret-tool 失败：{}", e))?;
        if !status.success() {
            return Err("写入系统凭据服务失败".to_string());
        }
        Ok(())
    }

    pub fn load_secret(target: &str, account: &str) -> Result<Option<String>, String> {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", target, "account", account])
            .output()
            .map_err(|e| format!("读取系统凭据服务失败：{}", e))?;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            return Ok(if text.is_empty() { None } else { Some(text) });
        }
        Ok(None)
    }

    pub fn delete_secret(target: &str, account: &str) -> Result<(), String> {
        let _ = Command::new("secret-tool")
            .args(["clear", "service", target, "account", account])
            .status();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn credential_store_roundtrip_write_read_update_delete() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let service = format!("unit_test_{}_{}", std::process::id(), stamp);
        let account = "oauth";

        // 1. 初始不存在返回 None
        assert_eq!(load_secret(&service, account).unwrap(), None);

        // 2. 写入并读回
        save_secret(&service, account, r#"{"access":"tok_1"}"#).unwrap();
        assert_eq!(
            load_secret(&service, account).unwrap().as_deref(),
            Some(r#"{"access":"tok_1"}"#)
        );

        // 3. 覆盖更新并读回
        save_secret(&service, account, r#"{"access":"tok_2"}"#).unwrap();
        assert_eq!(
            load_secret(&service, account).unwrap().as_deref(),
            Some(r#"{"access":"tok_2"}"#)
        );

        // 4. 删除与幂等删除
        delete_secret(&service, account).unwrap();
        assert_eq!(load_secret(&service, account).unwrap(), None);
        delete_secret(&service, account).unwrap();
    }
}
