use super::{Mode, operations};
use std::path::Path;

const MAX_PATCHES: usize = 256;

pub fn registration(socket: &Path, mode: Mode) -> String {
    let service = |name: &str, failure_policy: &str| {
        format!(
            "[[openshell.gateway.interceptors]]\n\
             name = \"{name}\"\n\
             grpc_endpoint = \"unix://{}\"\n\
             failure_policy = \"{failure_policy}\"\n\
             binding_policy = \"allowlist\"\n\
             max_patches = {MAX_PATCHES}\n\
             timeout = \"2s\"\n",
            socket.display()
        )
    };
    let binding = |operation: &str, phases: &str| {
        format!(
            "\n[[openshell.gateway.interceptors.bindings]]\n\
             rpc = \"{operation}\"\n\
             phases = [{phases}]\n"
        )
    };
    let asked: String = operations::asked_about()
        .map(|operation| {
            if operation == operations::IMPORT_PROFILES {
                binding(operation, "\"modify_operation\", \"validate\"")
            } else {
                binding(operation, "\"validate\"")
            }
        })
        .collect();
    let reported: String = operations::REPORTED
        .map(|operation| binding(operation, "\"post_commit\""))
        .concat();
    let asking = service("piecemeal", mode.failure_policy());
    let observing = service("piecemeal-observer", "fail_open");
    format!("{asking}{asked}\n{observing}{reported}")
}

#[cfg(test)]
mod tests {
    use super::{Mode, registration};
    use std::path::Path;

    #[test]
    fn the_example_registration_is_the_one_printed() {
        let example = include_str!("../../integrations/openshell/v0.1.12/gateway.toml");
        let socket = Path::new("/var/lib/piecemeal/interceptor.sock");
        assert_eq!(registration(socket, Mode::Enforcing), example);
    }
}
