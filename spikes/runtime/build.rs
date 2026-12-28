//! transcribe-cpp-sys 0.6.0 names the GPU SDK import libraries of a static
//! Windows build (`vulkan-1`, `cudart`, ...) without saying where they are.

use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for (feature, sdk, lib) in [
        ("CARGO_FEATURE_VULKAN", "VULKAN_SDK", "Lib"),
        ("CARGO_FEATURE_CUDA", "CUDA_PATH", "lib/x64"),
    ] {
        println!("cargo:rerun-if-env-changed={sdk}");
        if env::var_os(feature).is_none() {
            continue;
        }
        let root = env::var(sdk).unwrap_or_else(|_| panic!("{sdk} is not set"));
        let dir = Path::new(&root).join(lib);
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
}
