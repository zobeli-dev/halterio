//! Windows' view of a distro's files, `\\wsl.localhost\<distro>\home\me`
//! (or the older `\\wsl$\…`), and the same place as the distro sees it:
//! `/home/me` in `<distro>`.

/// A path inside a WSL distro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslPath {
    pub distro: String,
    /// Absolute, `/`-separated, without `.` or `..` components.
    pub path: String,
}

/// The UNC hosts Windows serves distros under.
const HOSTS: [&str; 2] = ["wsl.localhost", "wsl$"];

/// `path` as a place inside a distro, when it names one: any spelling
/// Windows accepts for `\\wsl.localhost\<distro>\…` or `\\wsl$\<distro>\…`
/// (forward slashes, the `\\?\UNC\` and `\\.\UNC\` verbatim prefixes, any
/// case for the host). A path with `.` or `..` components is refused rather
/// than resolved: whatever produced it should have normalized it.
pub fn parse_unc(path: &str) -> Option<WslPath> {
    let path = path.replace('/', "\\");
    let rest = ["\\\\?\\UNC\\", "\\\\.\\UNC\\"]
        .iter()
        .find_map(|prefix| strip_prefix_ignore_case(&path, prefix))
        .or_else(|| path.strip_prefix("\\\\"))?;
    let mut parts = rest.split('\\');
    let host = parts.next()?;
    if !HOSTS.iter().any(|known| known.eq_ignore_ascii_case(host)) {
        return None;
    }
    let distro = parts.next().filter(|name| valid_distro_name(name))?;
    let mut linux = String::new();
    for part in parts.filter(|part| !part.is_empty()) {
        if part == "." || part == ".." {
            return None;
        }
        linux.push('/');
        linux.push_str(part);
    }
    if linux.is_empty() {
        linux.push('/');
    }
    Some(WslPath {
        distro: distro.to_owned(),
        path: linux,
    })
}

/// The Windows path of `linux` (absolute) in `distro`, under
/// `\\wsl.localhost`. `None` for a relative path or one with `.`/`..`.
pub fn to_unc(distro: &str, linux: &str) -> Option<String> {
    if !valid_distro_name(distro) || !linux.starts_with('/') {
        return None;
    }
    let mut unc = format!("\\\\wsl.localhost\\{distro}");
    for part in linux.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." {
            return None;
        }
        unc.push('\\');
        unc.push_str(part);
    }
    Some(unc)
}

/// WSL accepts letters, digits, `.`, `-` and `_` in a distro's name.
pub fn valid_distro_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wsl(distro: &str, path: &str) -> Option<WslPath> {
        Some(WslPath {
            distro: distro.into(),
            path: path.into(),
        })
    }

    #[test]
    fn every_spelling_of_a_distro_path_maps_to_the_same_place() {
        for spelling in [
            r"\\wsl.localhost\Ubuntu\home\me\repo",
            r"\\wsl$\Ubuntu\home\me\repo",
            r"\\WSL.LOCALHOST\Ubuntu\home\me\repo\",
            "//wsl.localhost/Ubuntu/home/me/repo",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\me\repo",
            r"\\?\unc\wsl$\Ubuntu\home\\me\repo",
            r"\\.\UNC\wsl.localhost\Ubuntu\home\me\repo",
        ] {
            assert_eq!(
                parse_unc(spelling),
                wsl("Ubuntu", "/home/me/repo"),
                "{spelling}"
            );
        }
    }

    #[test]
    fn a_distro_root_is_slash() {
        assert_eq!(parse_unc(r"\\wsl.localhost\Debian"), wsl("Debian", "/"));
        assert_eq!(parse_unc(r"\\wsl.localhost\Debian\"), wsl("Debian", "/"));
    }

    #[test]
    fn other_paths_are_not_wsl_paths() {
        for path in [
            r"C:\Users\me\repo",
            r"\\server\share\repo",
            r"\\wsl.localhost",
            r"\\wsl.localhost\",
            r"\\wsl.localhost\bad name\home",
            r"\\?\C:\Users\me",
            "/home/me/repo",
            r"\\wsl.localhost\Ubuntu\home\..\etc",
            r"\\wsl.localhost\Ubuntu\.\home",
            "",
        ] {
            assert_eq!(parse_unc(path), None, "{path}");
        }
    }

    #[test]
    fn unicode_and_spaces_survive_the_round_trip() {
        let unc = to_unc("Ubuntu-24.04", "/home/me/my repo/日本語").unwrap();
        assert_eq!(unc, r"\\wsl.localhost\Ubuntu-24.04\home\me\my repo\日本語");
        assert_eq!(
            parse_unc(&unc),
            wsl("Ubuntu-24.04", "/home/me/my repo/日本語")
        );
    }

    #[test]
    fn to_unc_needs_an_absolute_clean_path_and_a_valid_name() {
        assert_eq!(
            to_unc("Ubuntu", "/").as_deref(),
            Some(r"\\wsl.localhost\Ubuntu")
        );
        assert_eq!(to_unc("Ubuntu", "home/me"), None);
        assert_eq!(to_unc("Ubuntu", "/home/../etc"), None);
        assert_eq!(to_unc("my distro", "/home"), None);
        assert_eq!(to_unc("", "/home"), None);
    }
}
