use crate::error::VeloxError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileManagerKind {
    WindowsExplorer,
    KdeDolphin,
    GnomeNautilus,
    XdgDesktopEntry,
}

impl FileManagerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::WindowsExplorer => "Windows Explorer",
            Self::KdeDolphin => "KDE Dolphin",
            Self::GnomeNautilus => "GNOME Nautilus",
            Self::XdgDesktopEntry => "XDG Desktop Entry & Icon",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::WindowsExplorer => "Right-click Copy/Move/Paste context menu (HKCU)",
            Self::KdeDolphin => "KIO service menu in Dolphin (Plasma 5/6)",
            Self::GnomeNautilus => "Right-click Scripts submenu in Nautilus",
            Self::XdgDesktopEntry => "Application launcher entry and hicolor icons",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationStatus {
    pub kind: FileManagerKind,
    pub detected: bool,
    pub installed: bool,
    pub location: String,
}

pub fn detect_integrations() -> Vec<IntegrationStatus> {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    detect_integrations_with_base(&base)
}

pub fn detect_integrations_with_base(data_local_dir: &Path) -> Vec<IntegrationStatus> {
    #[cfg(target_os = "windows")]
    {
        let _ = data_local_dir;
        vec![IntegrationStatus {
            kind: FileManagerKind::WindowsExplorer,
            detected: true,
            installed: windows_explorer_installed(),
            location: r"HKCU\Software\Classes\*\shell\VeloxCopy".to_string(),
        }]
    }

    #[cfg(not(target_os = "windows"))]
    {
        let dolphin_p6 = data_local_dir.join("kio/servicemenus/velox.desktop");
        let nautilus_copy = data_local_dir.join("nautilus/scripts/Copy with Velox");
        let xdg_desktop = data_local_dir.join("applications/velox.desktop");

        vec![
            IntegrationStatus {
                kind: FileManagerKind::XdgDesktopEntry,
                detected: true,
                installed: xdg_desktop.exists(),
                location: xdg_desktop.display().to_string(),
            },
            IntegrationStatus {
                kind: FileManagerKind::KdeDolphin,
                detected: command_exists("dolphin")
                    || data_local_dir.join("kio").exists()
                    || data_local_dir.join("kservices5").exists(),
                installed: dolphin_p6.exists(),
                location: dolphin_p6.display().to_string(),
            },
            IntegrationStatus {
                kind: FileManagerKind::GnomeNautilus,
                detected: command_exists("nautilus") || data_local_dir.join("nautilus").exists(),
                installed: nautilus_copy.exists(),
                location: nautilus_copy.display().to_string(),
            },
        ]
    }
}

pub fn install_integration(
    kind: FileManagerKind,
    exe_path: &Path,
    icon_svg_bytes: Option<&[u8]>,
    icon_png_bytes: Option<&[u8]>,
) -> Result<String, VeloxError> {
    let base = dirs::data_local_dir()
        .ok_or_else(|| VeloxError::Integration("Cannot locate user data directory".into()))?;
    install_integration_with_base(kind, exe_path, &base, icon_svg_bytes, icon_png_bytes)
}

pub fn install_integration_with_base(
    kind: FileManagerKind,
    exe_path: &Path,
    data_local_dir: &Path,
    icon_svg_bytes: Option<&[u8]>,
    icon_png_bytes: Option<&[u8]>,
) -> Result<String, VeloxError> {
    let exe = exe_path.display().to_string();
    match kind {
        FileManagerKind::XdgDesktopEntry => {
            let apps_dir = data_local_dir.join("applications");
            fs::create_dir_all(&apps_dir).map_err(|e| VeloxError::io(&apps_dir, e))?;
            let desktop_path = apps_dir.join("velox.desktop");
            let content = format!(
                "[Desktop Entry]\n\
                 Type=Application\n\
                 Name=Velox\n\
                 GenericName=File Transfer Utility\n\
                 Comment=Fast OS-aware file copier with BLAKE3 verification and smart queue\n\
                 Exec=\"{exe}\" %F\n\
                 Icon=velox\n\
                 Terminal=false\n\
                 Categories=Utility;FileTools;System;\n\
                 StartupWMClass=velox\n"
            );
            fs::write(&desktop_path, content).map_err(|e| VeloxError::io(&desktop_path, e))?;

            if let Some(svg) = icon_svg_bytes {
                let svg_dir = data_local_dir.join("icons/hicolor/scalable/apps");
                fs::create_dir_all(&svg_dir).map_err(|e| VeloxError::io(&svg_dir, e))?;
                let svg_path = svg_dir.join("velox.svg");
                fs::write(&svg_path, svg).map_err(|e| VeloxError::io(&svg_path, e))?;
            }
            if let Some(png) = icon_png_bytes {
                let png_dir = data_local_dir.join("icons/hicolor/256x256/apps");
                fs::create_dir_all(&png_dir).map_err(|e| VeloxError::io(&png_dir, e))?;
                let png_path = png_dir.join("velox.png");
                fs::write(&png_path, png).map_err(|e| VeloxError::io(&png_path, e))?;
            }
            Ok(format!("Installed {}", desktop_path.display()))
        }
        FileManagerKind::KdeDolphin => {
            let menu_content = format!(
                "[Desktop Entry]\n\
                 Type=Service\n\
                 MimeType=all/all;\n\
                 Actions=VeloxCopy;VeloxMove;\n\
                 X-KDE-Submenu=Velox\n\
                 X-KDE-Priority=TopLevel\n\
                 \n\
                 [Desktop Action VeloxCopy]\n\
                 Name=Copy with Velox\n\
                 Icon=velox\n\
                 Exec=\"{exe}\" copy %F\n\
                 \n\
                 [Desktop Action VeloxMove]\n\
                 Name=Move with Velox\n\
                 Icon=velox\n\
                 Exec=\"{exe}\" move %F\n"
            );

            let p6_dir = data_local_dir.join("kio/servicemenus");
            fs::create_dir_all(&p6_dir).map_err(|e| VeloxError::io(&p6_dir, e))?;
            let p6_path = p6_dir.join("velox.desktop");
            fs::write(&p6_path, &menu_content).map_err(|e| VeloxError::io(&p6_path, e))?;
            set_executable(&p6_path);

            let p5_parent = data_local_dir.join("kservices5");
            if p5_parent.exists() {
                let p5_dir = p5_parent.join("ServiceMenus");
                fs::create_dir_all(&p5_dir).map_err(|e| VeloxError::io(&p5_dir, e))?;
                let p5_path = p5_dir.join("velox.desktop");
                fs::write(&p5_path, &menu_content).map_err(|e| VeloxError::io(&p5_path, e))?;
                set_executable(&p5_path);
            }
            Ok(format!("Installed Dolphin menu at {}", p6_path.display()))
        }
        FileManagerKind::GnomeNautilus => {
            let scripts_dir = data_local_dir.join("nautilus/scripts");
            fs::create_dir_all(&scripts_dir).map_err(|e| VeloxError::io(&scripts_dir, e))?;

            let copy_script = nautilus_script_content(&exe, "copy");
            let move_script = nautilus_script_content(&exe, "move");

            let copy_path = scripts_dir.join("Copy with Velox");
            let move_path = scripts_dir.join("Move with Velox");
            fs::write(&copy_path, copy_script).map_err(|e| VeloxError::io(&copy_path, e))?;
            fs::write(&move_path, move_script).map_err(|e| VeloxError::io(&move_path, e))?;
            set_executable(&copy_path);
            set_executable(&move_path);

            Ok(format!(
                "Installed Nautilus scripts in {}",
                scripts_dir.display()
            ))
        }
        FileManagerKind::WindowsExplorer => {
            let reg_content = generate_windows_reg(exe_path);
            #[cfg(target_os = "windows")]
            {
                let tmp = std::env::temp_dir().join("velox-install.reg");
                fs::write(&tmp, &reg_content).map_err(|e| VeloxError::io(&tmp, e))?;
                let status = std::process::Command::new("reg")
                    .args(["import", &tmp.display().to_string()])
                    .status()
                    .map_err(|e| VeloxError::Integration(e.to_string()))?;
                let _ = fs::remove_file(&tmp);
                if status.success() {
                    Ok("Registered Windows Explorer context menu (HKCU)".into())
                } else {
                    Err(VeloxError::Integration(format!(
                        "reg import failed with {status}"
                    )))
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let out = data_local_dir.join("velox-context-menu.reg");
                fs::create_dir_all(data_local_dir)
                    .map_err(|e| VeloxError::io(data_local_dir, e))?;
                fs::write(&out, reg_content).map_err(|e| VeloxError::io(&out, e))?;
                Ok(format!("Generated Windows registry file at {}", out.display()))
            }
        }
    }
}

pub fn uninstall_integration(kind: FileManagerKind) -> Result<String, VeloxError> {
    let base = dirs::data_local_dir()
        .ok_or_else(|| VeloxError::Integration("Cannot locate user data directory".into()))?;
    uninstall_integration_with_base(kind, &base)
}

pub fn uninstall_integration_with_base(
    kind: FileManagerKind,
    data_local_dir: &Path,
) -> Result<String, VeloxError> {
    match kind {
        FileManagerKind::XdgDesktopEntry => {
            remove_if_exists(&data_local_dir.join("applications/velox.desktop"));
            remove_if_exists(&data_local_dir.join("icons/hicolor/scalable/apps/velox.svg"));
            remove_if_exists(&data_local_dir.join("icons/hicolor/256x256/apps/velox.png"));
            Ok("Removed XDG desktop entry and icons".into())
        }
        FileManagerKind::KdeDolphin => {
            remove_if_exists(&data_local_dir.join("kio/servicemenus/velox.desktop"));
            remove_if_exists(&data_local_dir.join("kservices5/ServiceMenus/velox.desktop"));
            Ok("Removed KDE Dolphin service menu".into())
        }
        FileManagerKind::GnomeNautilus => {
            remove_if_exists(&data_local_dir.join("nautilus/scripts/Copy with Velox"));
            remove_if_exists(&data_local_dir.join("nautilus/scripts/Move with Velox"));
            Ok("Removed GNOME Nautilus scripts".into())
        }
        FileManagerKind::WindowsExplorer => {
            #[cfg(target_os = "windows")]
            {
                for key in [
                    r"HKCU\Software\Classes\*\shell\VeloxCopy",
                    r"HKCU\Software\Classes\*\shell\VeloxMove",
                    r"HKCU\Software\Classes\Directory\shell\VeloxCopy",
                    r"HKCU\Software\Classes\Directory\shell\VeloxMove",
                    r"HKCU\Software\Classes\Directory\Background\shell\VeloxPaste",
                ] {
                    let _ = std::process::Command::new("reg")
                        .args(["delete", key, "/f"])
                        .status();
                }
                Ok("Removed Windows Explorer context menu entries".into())
            }
            #[cfg(not(target_os = "windows"))]
            {
                remove_if_exists(&data_local_dir.join("velox-context-menu.reg"));
                Ok("Removed generated Windows registry file".into())
            }
        }
    }
}

pub fn generate_windows_reg(exe_path: &Path) -> String {
    let escaped = exe_path.display().to_string().replace('\\', "\\\\");
    format!(
        "Windows Registry Editor Version 5.00\r\n\
         \r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\VeloxCopy]\r\n\
         @=\"Copy with Velox\"\r\n\
         \"Icon\"=\"{escaped}\"\r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\VeloxCopy\\command]\r\n\
         @=\"\\\"{escaped}\\\" copy \\\"%1\\\"\"\r\n\
         \r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\VeloxMove]\r\n\
         @=\"Move with Velox\"\r\n\
         \"Icon\"=\"{escaped}\"\r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\*\\shell\\VeloxMove\\command]\r\n\
         @=\"\\\"{escaped}\\\" move \\\"%1\\\"\"\r\n\
         \r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\VeloxCopy]\r\n\
         @=\"Copy folder with Velox\"\r\n\
         \"Icon\"=\"{escaped}\"\r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\VeloxCopy\\command]\r\n\
         @=\"\\\"{escaped}\\\" copy \\\"%1\\\"\"\r\n\
         \r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\VeloxMove]\r\n\
         @=\"Move folder with Velox\"\r\n\
         \"Icon\"=\"{escaped}\"\r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\VeloxMove\\command]\r\n\
         @=\"\\\"{escaped}\\\" move \\\"%1\\\"\"\r\n\
         \r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\Background\\shell\\VeloxPaste]\r\n\
         @=\"Open Velox here\"\r\n\
         \"Icon\"=\"{escaped}\"\r\n\
         [HKEY_CURRENT_USER\\Software\\Classes\\Directory\\Background\\shell\\VeloxPaste\\command]\r\n\
         @=\"\\\"{escaped}\\\" copy --to \\\"%V\\\"\"\r\n"
    )
}

fn nautilus_script_content(exe: &str, op: &str) -> String {
    format!(
        "#!/usr/bin/env bash\n\
         set -euo pipefail\n\
         IFS=$'\\n' read -r -d '' -a paths < <(printf '%s\\0' \"${{NAUTILUS_SCRIPT_SELECTED_FILE_PATHS:-}}\") || true\n\
         args=()\n\
         for p in \"${{paths[@]}}\"; do\n\
           [[ -n \"$p\" ]] && args+=(\"$p\")\n\
         done\n\
         if [[ ${{#args[@]}} -gt 0 ]]; then\n\
           exec \"{exe}\" {op} \"${{args[@]}}\"\n\
         fi\n"
    )
}

fn remove_if_exists(path: &Path) {
    if path.exists() {
        let _ = fs::remove_file(path);
    }
}

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o755);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) {}

#[cfg(not(target_os = "windows"))]
fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn windows_explorer_installed() -> bool {
    std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Classes\*\shell\VeloxCopy"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn install_and_uninstall_linux_integrations_in_tempdir() {
        let tmp = TempDir::new().unwrap();
        let exe = Path::new("/usr/local/bin/velox");

        install_integration_with_base(
            FileManagerKind::XdgDesktopEntry,
            exe,
            tmp.path(),
            Some(b"<svg/>"),
            Some(b"png"),
        )
        .unwrap();
        assert!(tmp.path().join("applications/velox.desktop").exists());
        assert!(
            tmp.path()
                .join("icons/hicolor/scalable/apps/velox.svg")
                .exists()
        );
        assert!(
            tmp.path()
                .join("icons/hicolor/256x256/apps/velox.png")
                .exists()
        );

        install_integration_with_base(FileManagerKind::KdeDolphin, exe, tmp.path(), None, None)
            .unwrap();
        let dolphin = fs::read_to_string(tmp.path().join("kio/servicemenus/velox.desktop")).unwrap();
        assert!(dolphin.contains("Copy with Velox"));
        assert!(dolphin.contains("Move with Velox"));

        install_integration_with_base(
            FileManagerKind::GnomeNautilus,
            exe,
            tmp.path(),
            None,
            None,
        )
        .unwrap();
        let nautilus =
            fs::read_to_string(tmp.path().join("nautilus/scripts/Copy with Velox")).unwrap();
        assert!(nautilus.contains("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS"));

        uninstall_integration_with_base(FileManagerKind::KdeDolphin, tmp.path()).unwrap();
        assert!(!tmp.path().join("kio/servicemenus/velox.desktop").exists());

        uninstall_integration_with_base(FileManagerKind::GnomeNautilus, tmp.path()).unwrap();
        assert!(!tmp.path().join("nautilus/scripts/Copy with Velox").exists());

        uninstall_integration_with_base(FileManagerKind::XdgDesktopEntry, tmp.path()).unwrap();
        assert!(!tmp.path().join("applications/velox.desktop").exists());
    }

    #[test]
    fn windows_reg_escapes_backslashes() {
        let reg = generate_windows_reg(Path::new(r"C:\Program Files\Velox\velox.exe"));
        assert!(reg.contains(r"C:\\Program Files\\Velox\\velox.exe"));
        assert!(reg.contains("VeloxCopy"));
        assert!(reg.contains("VeloxMove"));
        assert!(reg.contains("VeloxPaste"));
    }
}
