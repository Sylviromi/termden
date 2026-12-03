fn main() {
    // The app's build number, for in-app updates; scripts/android.sh sets it.
    let build = std::env::var("TERMDEN_APP_BUILD").unwrap_or_else(|_| "0".into());
    println!("cargo:rustc-env=TERMDEN_APP_BUILD={build}");
    println!("cargo:rerun-if-env-changed=TERMDEN_APP_BUILD");
    tauri_build::build()
}
