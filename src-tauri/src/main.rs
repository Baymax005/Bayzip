// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn strip_leading_end_of_options<'a, 'b>(targets: &'b [&'a str]) -> &'b [&'a str] {
    if targets.first().copied() == Some("--") {
        &targets[1..]
    } else {
        targets
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.len() >= 4 && args[1] == "--quick-compress" {
        let format = &args[2];
        let raw_targets: Vec<&str> = args[3..].iter().map(|s| s.trim_matches('\"')).collect();
        let targets = strip_leading_end_of_options(&raw_targets);
        if targets.is_empty() {
            eprintln!("Bayzip error: No target paths provided for --quick-compress");
            std::process::exit(1);
        }
        if let Err(e) = bayzip_lib::headless_quick_compress_targets(format, targets) {
            eprintln!("Bayzip error: {}", e);
            std::process::exit(1);
        }
        return;
    }
    if args.len() >= 3 && args[1] == "--headless-extract-here" {
        let raw_targets: Vec<&str> = args[2..].iter().map(|s| s.trim_matches('\"')).collect();
        let targets = strip_leading_end_of_options(&raw_targets);
        if targets.is_empty() {
            eprintln!("Bayzip error: No archive paths provided for --headless-extract-here");
            std::process::exit(1);
        }
        for target_clean in targets {
            if let Err(e) = bayzip_lib::headless_extract_here(target_clean) {
                eprintln!("Bayzip error: {}", e);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.len() >= 3 && args[1] == "--headless-extract-to-folder" {
        let raw_targets: Vec<&str> = args[2..].iter().map(|s| s.trim_matches('\"')).collect();
        let targets = strip_leading_end_of_options(&raw_targets);
        if targets.is_empty() {
            eprintln!("Bayzip error: No archive paths provided for --headless-extract-to-folder");
            std::process::exit(1);
        }
        for target_clean in targets {
            if let Err(e) = bayzip_lib::headless_extract_to_subfolder(target_clean) {
                eprintln!("Bayzip error: {}", e);
                std::process::exit(1);
            }
        }
        return;
    }
    bayzip_lib::run();
}
