// SPDX-License-Identifier: Apache-2.0
use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=NETWORKDIRECT_SDK");
    if env::var("TARGET").as_deref() != Ok("x86_64-pc-windows-msvc") {
        panic!("nd-transport requires the x86_64-pc-windows-msvc target");
    }
    // F5 already links the SDK. Its Rust backend only borrows an open COM adapter.
    if env::var_os("CARGO_FEATURE_CLI").is_none() {
        return;
    }
    let root = env::var_os("NETWORKDIRECT_SDK")
        .map(PathBuf::from)
        .expect("set NETWORKDIRECT_SDK to the extracted NetworkDirect 2.0.1 SDK directory");
    let lib = root.join("lib").join("x64").join("ndutil.lib");
    if !lib.is_file() {
        panic!("NetworkDirect helper library missing at {}", lib.display());
    }
    println!("cargo:rerun-if-changed={}", lib.display());
    println!(
        "cargo:rustc-link-search=native={}",
        lib.parent().unwrap().display()
    );
    // The NuGet archive uses MSVC LTCG objects. Pass it to link.exe intact.
    println!("cargo:rustc-link-lib=static:-bundle=ndutil");
    println!("cargo:rustc-link-lib=ws2_32");
    println!("cargo:rustc-link-lib=advapi32");
}
