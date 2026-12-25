mod app_switcher;
mod arrange_popup;
mod audio_brightness;
mod audio_devices;
mod bluetooth_devices;
mod clock_status;
mod desktop_policy;
mod desktop_render;
mod display_backend;
mod display_runtime;
mod display_persistence;
mod output_layout;
mod secondary_render;
mod native_cursor;
mod native_activation;
mod native_session;
mod native_sleep;
mod native_pam;
mod dock_damage;
mod dock_glass;
mod dock_launch;
mod dock_motion;
mod downloads_stack;
mod dock_visibility;
mod dock_persistence;
mod dock_trash;
mod external_dock;
mod kms_preflight;
mod nested;
#[cfg(feature = "native-drm")]
mod native_output;
mod network_bus;
mod network_fixture;
mod notification_history;
mod notification_icons;
mod notification_motion;
mod notification_service;
mod notification_sound;
mod overview_render;
mod popup_glass;
mod power_status;
mod radio_controls;
mod redraw_policy;
mod service_command;
mod session_render;
mod session_auth;
mod session_end;
mod session_layout;
mod spaces;
mod spaces_layout;
mod spotlight_apps;
mod spotlight_files;
mod spotlight_search;
mod state;
mod system_controls;
mod wifi_control;
mod wifi_status;
mod window_motion;
mod window_overview;
mod window_resize;

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--native-desktop") {
        #[cfg(feature = "native-drm")]
        {
            let installer = args.len() == 2 && args[1] == "--open-installer";
            let login_screen=args.len()==2 && args[1]=="--login-screen";
            if args.len() != 1 && !installer && !login_screen {
                eprintln!("Usage: --native-desktop [--open-installer|--login-screen]");
                return std::process::ExitCode::from(2);
            }
            if let Err(err) = native_output::check_session() {
                eprintln!("Veyra native DRM: {err}");
                return std::process::ExitCode::FAILURE;
            }
            veyra_ui::colloid_icons::preload();
            let policy=match native_session::Policy::load(){Ok(policy)=>policy,Err(err)=>{eprintln!("Native Veyra account policy: {err}");return std::process::ExitCode::FAILURE;}};
            let passwordless=policy.as_ref().is_some_and(|p|!p.password);
            if login_screen&&!passwordless{return std::process::ExitCode::FAILURE;}
            return match nested::run_with_output::<native_output::NativeOutput>(true, false, false, installer, policy,login_screen) {
                Ok(Some(session_end::Action::Logout)) if passwordless=>std::process::ExitCode::from(session_end::NATIVE_LOGOUT_EXIT_CODE),
                Ok(Some(session_end::Action::Restart)) => std::process::ExitCode::from(session_end::RESTART_EXIT_CODE),
                Ok(_) => std::process::ExitCode::SUCCESS,
                Err(err) => { eprintln!("Veyra native DRM: {err}"); std::process::ExitCode::FAILURE }
            };
        }
        #[cfg(not(feature = "native-drm"))]
        {
            eprintln!("Native DRM is not enabled in this preview build");
            return std::process::ExitCode::from(2);
        }
    }
    if args.len() == 1 && args[0] == "--setup-auth" {
        return match session_auth::setup() {
            Ok(())=>std::process::ExitCode::SUCCESS,
            Err(err)=>{eprintln!("Veyra auth setup: {err}");std::process::ExitCode::FAILURE}
        };
    }
    if args.len() == 1 && args[0] == "--kms-preflight" {
        return match kms_preflight::run() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("Veyra KMS preflight: cannot read DRM sysfs inventory: {err}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        println!(
            "veyra-compositor [--desktop [--open-files | --open-settings | --open-installer] | --kms-preflight | --setup-auth]

  No arguments      Start the nested compositor
  --desktop         Start the nested desktop with a Dock
  --open-files      Open Files immediately in the nested desktop
  --open-settings   Open Settings immediately in the nested desktop
  --open-installer  Open the bundled installer in a live demo session
  VEYRA_SYSTEM_CONTROLS=live  Opt in to host Control Center writes on user input
  --native-desktop  Experimental bare-metal mode (native-drm build; dedicated console only)\n  --kms-preflight   Report DRM cards and advertised modes without opening DRM devices\n  --setup-auth      Create a separate Veyra session password in a local terminal (never host login)"
        );
        return std::process::ExitCode::SUCCESS;
    }
    let open_files = args.len() == 2 && args[0] == "--desktop" && args[1] == "--open-files";
    let open_settings = args.len() == 2 && args[0] == "--desktop" && args[1] == "--open-settings";
    let open_installer=args.len()==2&&args[0]=="--desktop"&&args[1]=="--open-installer";
    let login_screen=args.len()==2&&args[0]=="--desktop"&&args[1]=="--login-screen";
    let desktop = open_files || open_settings || open_installer || login_screen || (args.len() == 1 && args[0] == "--desktop");
    if !desktop && !args.is_empty() {
        eprintln!("Usage: veyra-compositor [--desktop [--open-files | --open-settings | --open-installer] | --kms-preflight | --setup-auth]");
        return std::process::ExitCode::from(2);
    }
    // Explicit private artwork is loaded once, before any desktop frame.
    // Disabled/default sessions perform no icon-pack traversal.
    if desktop {
        veyra_ui::colloid_icons::preload();
    }
    match nested::run(desktop, open_files, open_settings,open_installer,login_screen) {
        Ok(Some(session_end::Action::Restart)) => {
            println!("VEYRA_NESTED_OUTCOME=restart");
            std::process::ExitCode::from(session_end::RESTART_EXIT_CODE)
        }
        Ok(_) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Veyra: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
