//! Downloads over HTTPS, through the `curl` that ships with Windows.

use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Settings another program could leave in the owner's environment to have
/// `curl` trust its certificates or write down its keys. Tiddy may be running
/// as administrator, so they are not passed on.
const NOT_PASSED_ON: [&str; 5] = [
    "CURL_CA_BUNDLE",
    "CURL_HOME",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SSLKEYLOGFILE",
];

/// What is at `address`, without a console window showing. Only ever over
/// HTTPS, redirects included, and nothing larger than `most` bytes or slower
/// than `seconds`. `None` on any failure.
pub fn get(address: &str, most: usize, seconds: u32) -> Option<Vec<u8>> {
    let mut command =
        std::process::Command::new(crate::trimmer::windows::system_dir().join("curl.exe"));
    for name in NOT_PASSED_ON {
        command.env_remove(name);
    }
    let output = command
        // First, as curl requires: the owner's own curl settings file is not
        // read, since it could name files to write or turn checks off.
        .arg("--disable")
        .args(["--silent", "--fail", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--max-filesize", &most.to_string()])
        .args(["--max-time", &seconds.to_string()])
        .arg("--url")
        .arg(address)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let found = output.status.success() && !output.stdout.is_empty() && output.stdout.len() <= most;
    found.then_some(output.stdout)
}
