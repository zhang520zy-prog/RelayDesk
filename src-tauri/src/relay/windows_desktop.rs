//! Windows 桌面端（MSIX/Store 与经典 exe）进程启动/识别辅助。
//!
//! 这些函数只在 Windows 编译；RelayDesk 不在生产中使用 `/F` 强杀桌面进程。

use std::path::{Path, PathBuf};

use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Debug)]
pub(crate) struct WindowsMsixApp {
    pub package_family: String,
    pub app_id: Option<String>,
    pub install_location: PathBuf,
}

fn powershell_output(script: &str) -> Option<String> {
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = crate::commands::decode_command_output(&output.stdout);
    let text = text.trim().trim_matches('"').to_string();
    (!text.is_empty()).then_some(text)
}

fn valid_package_family(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn ps_single_quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub(crate) fn find_msix_install_location_by_name(name: &str) -> Option<PathBuf> {
    powershell_output(&format!(
        "Get-AppxPackage -Name '*{name}*' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty InstallLocation"
    ))
    .map(PathBuf::from)
}

pub(crate) fn find_msix_package_family_by_name(name: &str) -> Option<String> {
    let family = powershell_output(&format!(
        "Get-AppxPackage -Name '*{name}*' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty PackageFamilyName"
    ))?;
    valid_package_family(&family).then_some(family)
}

pub(crate) fn find_msix_start_app_id_by_family(family: &str) -> Option<String> {
    if !valid_package_family(family) {
        return None;
    }
    let prefix = format!("{family}!");
    let script = format!(
        "Get-StartApps | Where-Object {{ $_.AppID -like '{prefix}*' }} | Select-Object -First 1 -ExpandProperty AppID"
    );
    if let Some(app_id) = powershell_output(&script).filter(|app_id| app_id.starts_with(&prefix)) {
        return Some(app_id);
    }

    // 少数安装没有 Start-menu 快捷方式记录时，Get-StartApps 会为空；
    // 改从包清单读取 <Application Id="...">。Get-AppxPackageManifest 由
    // Windows 读取清单，避免直接访问受限的 WindowsApps 目录。
    let quoted = ps_single_quoted(family);
    let script = format!(
        "$pkg = Get-AppxPackage -ErrorAction SilentlyContinue | Where-Object {{ $_.PackageFamilyName -eq {quoted} }} | Select-Object -First 1;
         if ($pkg) {{
           $manifest = $pkg | Get-AppxPackageManifest;
           $id = @($manifest.Package.Applications.Application) | Select-Object -First 1 -ExpandProperty Id;
           if ($id) {{ \"$($pkg.PackageFamilyName)!$id\" }}
         }}"
    );
    powershell_output(&script).filter(|app_id| app_id.starts_with(&prefix))
}

pub(crate) fn find_msix_start_app_id_by_name(name: &str) -> Option<String> {
    let family = find_msix_package_family_by_name(name)?;
    find_msix_start_app_id_by_family(&family)
}

pub(crate) fn find_msix_app_by_family(family: &str) -> Option<WindowsMsixApp> {
    if !valid_package_family(family) {
        return None;
    }
    let quoted = ps_single_quoted(family);
    let location = powershell_output(&format!(
        "Get-AppxPackage -ErrorAction SilentlyContinue | Where-Object {{ $_.PackageFamilyName -eq {quoted} }} | Select-Object -First 1 -ExpandProperty InstallLocation"
    ))?;
    let app_id = find_msix_start_app_id_by_family(family);
    Some(WindowsMsixApp {
        package_family: family.to_string(),
        app_id,
        install_location: PathBuf::from(location),
    })
}

pub(crate) fn launch_msix_app(app_id: &str) -> Result<(), String> {
    std::process::Command::new("explorer")
        .arg(format!("shell:AppsFolder\\{app_id}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("relay.launch_failed: {e}"))
}

/// MSIX 桌面进程 pid。优先返回有主窗口的进程；无窗口（托盘/后台）时退回首个
/// 可执行路径属于当前包的进程。绝不按进程名裸匹配。
pub(crate) fn running_msix_pid(install_location: &Path) -> Option<u32> {
    let path = ps_single_quoted(&install_location.to_string_lossy());
    let script = format!(
        "$path = {path};\n\
         $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object {{\n\
           try {{ $_.Path -and $_.Path.StartsWith($path, [System.StringComparison]::OrdinalIgnoreCase) }} catch {{ $false }}\n\
         }};\n\
         $main = $procs | Where-Object {{ $_.MainWindowHandle -ne 0 }} | Select-Object -First 1;\n\
         if ($main) {{ $main.Id }} else {{ $procs | Select-Object -First 1 -ExpandProperty Id }}"
    );
    powershell_output(&script)?.parse::<u32>().ok()
}

pub(crate) fn pid_alive(pid: u32) -> bool {
    powershell_output(&format!(
        "Get-Process -Id {pid} -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Id"
    ))
    .and_then(|value| value.parse::<u32>().ok())
        == Some(pid)
}

/// 请求正常退出。`/F` 绝不能出现在这里；taskkill 默认向 GUI 进程发送 WM_CLOSE。
pub(crate) fn request_graceful_quit(pid: u32) -> Result<(), String> {
    let status = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("taskkill failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("taskkill exited with {status}"))
    }
}
