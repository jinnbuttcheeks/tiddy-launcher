//! Tiddy's elevated helper. Started with admin rights by a scheduled task
//! when the launcher asks, it answers the launcher's requests over a named
//! pipe and exits. See `tiddy::trimmer::helper`.

#![windows_subsystem = "windows"]

use std::io::Write;

fn main() {
    let data_dir = tiddy::store::data_dir();
    let result = tiddy::trimmer::helper::serve(&data_dir);
    if let Err(error) = &result {
        // The helper has no window and no console; a line in the data
        // folder is the only place a failure can be seen.
        let _ = std::fs::create_dir_all(&data_dir);
        if let Ok(mut log) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(data_dir.join("helper.log"))
        {
            let _ = writeln!(log, "{} {error}", tiddy::trimmer::journal::now_text());
        }
    }
    std::process::exit(i32::from(result.is_err()));
}
