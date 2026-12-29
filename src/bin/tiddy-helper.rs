//! Tiddy's elevated helper. Started with admin rights by a scheduled task
//! when the launcher asks, it answers the launcher's requests over a named
//! pipe and exits. See `tiddy::trimmer::helper`.

#![windows_subsystem = "windows"]

fn main() {
    let result = tiddy::trimmer::helper::serve(&tiddy::store::data_dir());
    if let Err(error) = &result {
        tiddy::trimmer::helper::log_failure(error);
    }
    std::process::exit(i32::from(result.is_err()));
}
