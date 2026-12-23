#[cfg(feature = "openshell")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pinned = "../../third_party/openshell/v0.1.12/proto";
    println!("cargo:rerun-if-changed={pinned}");
    let includes = [format!("{pinned}/stub"), pinned.to_string()];
    let files = protox::compile(["gateway_interceptor.proto"], includes)?;
    tonic_prost_build::configure()
        .btree_map(".")
        .include_file("openshell.rs")
        .compile_fds(files)?;
    Ok(())
}

#[cfg(not(feature = "openshell"))]
fn main() {}
