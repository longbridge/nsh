//! The development host with `nsh/base` (all of `nsh/base`).

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    {
        // Runs any app's JS: every part of `nsh/base` it may import.
        #[cfg_attr(not(feature = "parts"), expect(unused_mut))]
        let mut sets = vec![nsh_base::registry()];
        // The prebuilt nshm of the app `nsh run` or `nsh test` starts it for.
        #[cfg(feature = "parts")]
        match nsh_dev::prebuilt::from_env() {
            Ok(prebuilt) => sets.extend(prebuilt),
            Err(why) => {
                eprintln!("{why}");
                return std::process::ExitCode::FAILURE;
            }
        }
        nsh_platform_macos::set_ui_sets(sets);
    }
    nsh_macos_host::main()
}
