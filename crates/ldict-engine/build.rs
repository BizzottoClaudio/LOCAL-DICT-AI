//! In a static Windows build, transcribe-cpp-sys 0.6.0 names `vulkan-1`
//! without saying where it is. From here it reaches every crate that links it.

use std::env;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=VULKAN_SDK");
    if env::var_os("CARGO_FEATURE_VULKAN").is_none()
        || env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
    {
        return;
    }
    let sdk = env::var("VULKAN_SDK").expect("VULKAN_SDK is not set: is the Vulkan SDK installed?");
    let libraries = Path::new(&sdk).join("Lib");
    println!("cargo:rustc-link-search=native={}", libraries.display());
}
