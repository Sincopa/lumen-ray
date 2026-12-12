use super::*;

#[test]
fn service_command_names_the_quoted_binary() {
    assert_eq!(
        command_binary(
            r#""C:\Program Files\Lumen Tunnel\lumen-tunnel-service.exe" --lumen-service"#
        ),
        PathBuf::from(r"C:\Program Files\Lumen Tunnel\lumen-tunnel-service.exe")
    );
    assert_eq!(
        command_binary(r"C:\Windows\service.exe --flag"),
        PathBuf::from(r"C:\Windows\service.exe")
    );
}

#[test]
fn paths_compare_without_case_or_verbatim_prefix() {
    assert!(same_path(
        Path::new(r"C:\Program Files\Lumen Tunnel\X.exe"),
        Path::new(r"\\?\c:\program files\lumen tunnel\x.exe")
    ));
    assert!(!same_path(
        Path::new(r"C:\Program Files\Lumen Tunnel\x.exe"),
        Path::new(r"C:\Users\x\AppData\Local\Lumen\x.exe")
    ));
}

#[test]
fn service_binary_lives_in_program_files() {
    let binary = service_binary().unwrap();
    let program_files = program_files().unwrap();
    assert!(binary.starts_with(&program_files));
    assert!(binary.ends_with(Path::new(DIRECTORY).join(BINARY)));
}

#[test]
fn descriptors_parse() {
    for sddl in [PIPE_SDDL, SERVICE_SDDL, DIRECTORY_SDDL] {
        assert_eq!(with_descriptor(sddl, |_| ()), Some(()), "{sddl}");
    }
}

#[test]
fn client_access_is_what_the_pipe_grants() {
    assert!(PIPE_SDDL.ends_with(&format!("(A;;{:#x};;;IU)", CLIENT_ACCESS)));
    assert_eq!(CLIENT_ACCESS & 0x4, 0);
}
