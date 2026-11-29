// SPDX-License-Identifier: Apache-2.0
//! `-simpeer PORT IMAGE`: the loopback peer the F5 fixture drives.

use std::env;
use std::path::Path;
use std::process;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 4 || args[1] != "-simpeer" {
        eprintln!(
            "usage: {} -simpeer PORT IMAGE",
            args.first().map(String::as_str).unwrap_or("f5-target")
        );
        process::exit(2);
    }
    let port = match args[2].parse::<u16>() {
        Ok(port) if port != 0 => port,
        _ => {
            eprintln!("invalid port: {}", args[2]);
            process::exit(2);
        }
    };
    if let Err(error) = f5_target::transport::serve(port, Path::new(&args[3])) {
        eprintln!("f5-target: {error}");
        process::exit(1);
    }
}
