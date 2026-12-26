//! Find `wsl.exe` and the distros it knows.
//!
//! `wsl.exe --list --verbose` prints a table in UTF-16LE (UTF-8 with
//! `WSL_UTF8=1`, which newer builds honor), localized, with a `*` before the
//! default distro:
//!
//! ```text
//!   NAME            STATE           VERSION
//! * Ubuntu          Running         2
//!   docker-desktop  Stopped         2
//! ```
//!
//! Distro names can't contain spaces, but localized states can ("Wird
//! ausgeführt"), so a row is: optional `*`, the name, the state words, and
//! the version number last. The header is the one row without a number at
//! the end, whatever its language.

use serde::Serialize;

/// Distros other tools register for themselves. Listed, never offered.
const TOOL_DISTROS: &[&str] = &[
    "docker-desktop",
    "docker-desktop-data",
    "rancher-desktop",
    "rancher-desktop-data",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distro {
    pub name: String,
    pub is_default: bool,
    pub state: DistroState,
    /// 1 or 2.
    pub version: u8,
    /// One of [`TOOL_DISTROS`]: Docker's or Rancher's own, not the user's.
    pub hidden: bool,
}

/// Serialized as `running`, `stopped`, `installing`, `converting`,
/// `uninstalling`, or the printed text for any other state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DistroState {
    Running,
    Stopped,
    Installing,
    Converting,
    Uninstalling,
    /// A state this parser doesn't know, such as a localized one, as printed.
    Other(String),
}

impl Serialize for DistroState {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Installing => "installing",
            Self::Converting => "converting",
            Self::Uninstalling => "uninstalling",
            Self::Other(text) => text,
        })
    }
}

impl DistroState {
    fn parse(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "stopped" => Self::Stopped,
            "installing" => Self::Installing,
            "converting" => Self::Converting,
            "uninstalling" => Self::Uninstalling,
            _ => Self::Other(text.to_owned()),
        }
    }
}

/// `wsl.exe --list --verbose`'s output, as bytes in either encoding.
pub fn parse_list_verbose(output: &[u8]) -> Vec<Distro> {
    decode(output).lines().filter_map(parse_row).collect()
}

fn parse_row(line: &str) -> Option<Distro> {
    let line = line.trim();
    let (is_default, rest) = match line.strip_prefix('*') {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let version: u8 = words.pop()?.parse().ok()?;
    if words.len() < 2 {
        return None;
    }
    let name = words.remove(0).to_owned();
    let state = DistroState::parse(&words.join(" "));
    let hidden = TOOL_DISTROS
        .iter()
        .any(|tool| tool.eq_ignore_ascii_case(&name));
    Some(Distro {
        name,
        is_default,
        state,
        version,
        hidden,
    })
}

/// UTF-16LE when the bytes say so (a BOM, or a NUL in every odd byte of
/// ASCII text), else UTF-8. Either way, lossy.
fn decode(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xFF, 0xFE])
        || (bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes[1] == 0 && bytes[0] != 0);
    if !utf16 {
        return String::from_utf8_lossy(bytes)
            .trim_start_matches('\u{feff}')
            .to_owned();
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_start_matches('\u{feff}')
        .replace('\0', "")
}

/// `%SystemRoot%\System32\wsl.exe`, when WSL is installed.
#[cfg(windows)]
pub fn wsl_exe() -> Option<std::path::PathBuf> {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("windir"))
        .filter(|root| !root.is_empty())?;
    let exe = std::path::PathBuf::from(root)
        .join("System32")
        .join("wsl.exe");
    exe.is_file().then_some(exe)
}

#[cfg(not(windows))]
pub fn wsl_exe() -> Option<std::path::PathBuf> {
    None
}

/// How long `wsl.exe --list` may take. It answers from the registry in
/// milliseconds; a first call can wait on the WSL service starting.
#[cfg(windows)]
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The registered distros.
#[cfg(windows)]
pub async fn list() -> Result<Vec<Distro>, String> {
    use std::os::windows::process::CommandExt;
    let exe = wsl_exe().ok_or_else(|| "WSL is not installed".to_owned())?;
    let mut command = tokio::process::Command::new(exe);
    command
        .args(["--list", "--verbose"])
        .env("WSL_UTF8", "1")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    // CREATE_NO_WINDOW: the engine has no console for wsl.exe to share.
    command.as_std_mut().creation_flags(0x0800_0000);
    let output = tokio::time::timeout(LIST_TIMEOUT, command.output())
        .await
        .map_err(|_| "wsl.exe --list didn't answer within 20 seconds".to_owned())?
        .map_err(|error| format!("couldn't run wsl.exe: {error}"))?;
    let distros = parse_list_verbose(&output.stdout);
    // With no distros, wsl.exe exits non-zero and says how to install one.
    // That's an empty list, not an error.
    if output.status.success() || (distros.is_empty() && no_distributions(&output)) {
        return Ok(distros);
    }
    let message = decode(&output.stderr);
    let message = if message.trim().is_empty() {
        decode(&output.stdout)
    } else {
        message
    };
    Err(format!("wsl.exe --list failed: {}", message.trim()))
}

#[cfg(not(windows))]
pub async fn list() -> Result<Vec<Distro>, String> {
    Err("WSL is only available on Windows".into())
}

/// wsl.exe's exit code for "no installed distributions" is the generic
/// failure, so tell it apart by what it printed: a non-zero exit with a
/// table that has no rows, or no table at all.
#[cfg(windows)]
fn no_distributions(output: &std::process::Output) -> bool {
    let text = decode(&output.stdout) + &decode(&output.stderr);
    text.contains("WSL_E_DEFAULT_DISTRO_NOT_FOUND")
        || text
            .to_ascii_lowercase()
            .contains("no installed distributions")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str, bom: bool) -> Vec<u8> {
        let mut bytes = if bom { vec![0xFF, 0xFE] } else { Vec::new() };
        for unit in text.encode_utf16() {
            bytes.extend(unit.to_le_bytes());
        }
        bytes
    }

    const TABLE: &str = "  NAME                   STATE           VERSION\r\n\
                         * Ubuntu-24.04           Running         2\r\n  \
                         Debian                 Stopped         1\r\n  \
                         docker-desktop         Stopped         2\r\n";

    fn expected() -> Vec<Distro> {
        vec![
            Distro {
                name: "Ubuntu-24.04".into(),
                is_default: true,
                state: DistroState::Running,
                version: 2,
                hidden: false,
            },
            Distro {
                name: "Debian".into(),
                is_default: false,
                state: DistroState::Stopped,
                version: 1,
                hidden: false,
            },
            Distro {
                name: "docker-desktop".into(),
                is_default: false,
                state: DistroState::Stopped,
                version: 2,
                hidden: true,
            },
        ]
    }

    #[test]
    fn reads_the_table_in_every_encoding_wsl_prints() {
        assert_eq!(parse_list_verbose(&utf16(TABLE, false)), expected());
        assert_eq!(parse_list_verbose(&utf16(TABLE, true)), expected());
        assert_eq!(parse_list_verbose(TABLE.as_bytes()), expected());
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend(TABLE.as_bytes());
        assert_eq!(parse_list_verbose(&bom), expected());
    }

    #[test]
    fn a_localized_table_keeps_its_rows_and_multi_word_states() {
        let table = "  NAME      STATUS             VERSION\r\n\
                     * Ubuntu    Wird ausgeführt    2\r\n  \
                     Alpine    Beendet            2\r\n";
        let distros = parse_list_verbose(&utf16(table, false));
        assert_eq!(distros.len(), 2);
        assert_eq!(distros[0].name, "Ubuntu");
        assert!(distros[0].is_default);
        assert_eq!(
            distros[0].state,
            DistroState::Other("Wird ausgeführt".into())
        );
        assert_eq!(distros[1].state, DistroState::Other("Beendet".into()));
    }

    #[test]
    fn the_no_distributions_message_is_an_empty_list() {
        let text = "Windows Subsystem for Linux has no installed distributions.\r\n\
                    You can resolve this by installing a distribution with the instructions below:\r\n\
                    \r\nUse 'wsl.exe --list --online' to list available distributions\r\n";
        assert!(parse_list_verbose(&utf16(text, false)).is_empty());
    }

    #[test]
    fn a_row_needs_a_name_a_state_and_a_version() {
        assert_eq!(parse_row("* Ubuntu 2"), None);
        assert_eq!(parse_row("Ubuntu Running two"), None);
        assert_eq!(parse_row(""), None);
        assert_eq!(parse_row("*"), None);
        assert_eq!(parse_row("Ubuntu Running 300"), None);
    }

    #[test]
    fn tool_distros_are_hidden_whatever_their_case() {
        let row = parse_row("  Rancher-Desktop   Running   2").unwrap();
        assert!(row.hidden);
        assert!(!parse_row("  docker   Running   2").unwrap().hidden);
    }

    #[test]
    fn states_serialize_as_plain_names_and_unknown_ones_keep_their_text() {
        assert_eq!(
            serde_json::to_value(DistroState::Installing).unwrap(),
            serde_json::json!("installing")
        );
        assert_eq!(
            serde_json::to_value(DistroState::Other("Beendet".into())).unwrap(),
            serde_json::json!("Beendet")
        );
    }
}
