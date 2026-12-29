//! In a static Windows build, transcribe-cpp-sys 0.6.0 names `vulkan-1`
//! without saying where it is, and omits the CUDA libraries altogether
//! (handy-computer/transcribe.cpp#79). Both are filled in here.

use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let cuda = ["cudart", "cublas", "cublasLt", "cuda"].as_slice();
    for (feature, sdk, dir, libs) in [
        ("CARGO_FEATURE_VULKAN", "VULKAN_SDK", "Lib", [].as_slice()),
        ("CARGO_FEATURE_CUDA", "CUDA_PATH", "lib/x64", cuda),
    ] {
        println!("cargo:rerun-if-env-changed={sdk}");
        if env::var_os(feature).is_none() {
            continue;
        }
        let root = env::var(sdk).unwrap_or_else(|_| panic!("{sdk} is not set"));
        let dir = Path::new(&root).join(dir);
        println!("cargo:rustc-link-search=native={}", dir.display());
        for lib in libs {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    }
}
