//! Generates the gateway interceptor contract from upstream's protobuf files. `protox` reads
//! them, so that a build needs no protobuf compiler.

#[cfg(feature = "openshell")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pinned = "integrations/openshell/v0.1.12/proto";
    println!("cargo:rerun-if-changed={pinned}");
    let includes = [pinned.to_string(), format!("{pinned}/stub")];
    let files = protox::compile(["gateway_interceptor.proto"], includes)?;
    tonic_prost_build::configure()
        .btree_map(".")
        .include_file("openshell.rs")
        .compile_fds(files)?;
    Ok(())
}

#[cfg(not(feature = "openshell"))]
fn main() {}
