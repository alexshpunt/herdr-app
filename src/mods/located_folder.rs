//! Translate a Windows picker result only when its WSL distro has an explicit machine mapping.

pub(crate) fn locate(
    path: &str,
    mappings: &[(&str, &str)],
) -> Result<(String, Option<String>), String> {
    let unc = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\"));
    let Some(unc) = unc else {
        return Ok((path.to_owned(), None));
    };
    let mut parts = unc.split('\\');
    let host = parts.next().unwrap_or_default();
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return Ok((path.to_owned(), None));
    }
    let distro = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| "Select a folder within a WSL distribution".to_string())?;
    let mut names = mappings
        .iter()
        .filter(|(_, configured)| configured.eq_ignore_ascii_case(distro));
    let machine = names
        .next()
        .ok_or_else(|| format!("No machine is configured for WSL distribution {distro}"))?
        .0;
    if names.next().is_some() {
        return Err(format!(
            "More than one machine is configured for WSL distribution {distro}"
        ));
    }
    let suffix = parts
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    Ok((format!("/{suffix}"), Some(machine.to_owned())))
}

/// Check an absolute directory on a Unix machine without interpreting the path as shell code.
pub(crate) fn remote_exists_with(
    path: &str,
    run: impl FnOnce(&str, &[String]) -> Result<(i32, Vec<u8>, Vec<u8>), String>,
) -> Result<bool, String> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err("Enter an absolute Unix folder path".into());
    }
    let args = vec![
        "-c".into(),
        "test -d \"$1\"".into(),
        "sh".into(),
        path.into(),
    ];
    let (code, _, stderr) = run("sh", &args)?;
    match code {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(format!(
            "Folder check failed: {}",
            String::from_utf8_lossy(&stderr)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_folder_checks_pass_paths_as_arguments_and_report_failures() {
        let path = "/tmp/a folder/$(not-a-command)";
        assert!(
            remote_exists_with(path, |command, args| {
                assert_eq!(command, "sh");
                assert_eq!(args.last().unwrap(), path);
                Ok((0, vec![], vec![]))
            })
            .unwrap()
        );
        assert!(!remote_exists_with("/missing", |_, _| Ok((1, vec![], vec![]))).unwrap());
        assert!(
            remote_exists_with("relative", |_, _| panic!("must reject before running")).is_err()
        );
        assert!(remote_exists_with("/path", |_, _| Err("disconnected".into())).is_err());
        assert!(remote_exists_with("/path", |_, _| Ok((2, vec![], vec![]))).is_err());
    }

    #[test]
    fn picker_results_keep_the_correct_machine_and_path() {
        let mappings = [("workstation", "Ubuntu")];
        assert_eq!(
            locate(r"\\?\UNC\wsl.localhost\Ubuntu\home\project", &mappings).unwrap(),
            ("/home/project".into(), Some("workstation".into()))
        );
        assert_eq!(
            locate(r"\\server\share\project", &mappings).unwrap(),
            (r"\\server\share\project".into(), None)
        );
        assert!(locate(r"\\wsl.localhost\", &mappings).is_err());
        assert_eq!(
            locate(r"C:\code\app", &mappings).unwrap(),
            (r"C:\code\app".into(), None)
        );
        assert_eq!(
            locate(r"\\wsl.localhost\Ubuntu\home\me\project", &mappings).unwrap(),
            ("/home/me/project".into(), Some("workstation".into()))
        );
        assert_eq!(
            locate(r"\\wsl$\UBUNTU", &mappings).unwrap(),
            ("/".into(), Some("workstation".into()))
        );
        assert!(locate(r"\\wsl.localhost\Other\home", &mappings).is_err());
        assert!(
            locate(
                r"\\wsl.localhost\Ubuntu\home",
                &[("one", "Ubuntu"), ("two", "ubuntu")]
            )
            .is_err()
        );
    }
}
