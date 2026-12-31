//! `src/protocol` is what the files of `proto/` give, for the calls the client makes. It is
//! committed, so that building needs neither `protoc` nor the generator. To write it again:
//!
//! ```sh
//! cargo test -p gargouille-sandbox-openshell --test protocol -- --ignored
//! ```

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use prost_types::{DescriptorProto, FileDescriptorSet};

/// The calls of the gateway the client makes.
const CALLS: [&str; 17] = [
    "Health",
    "CreateSandbox",
    "GetSandbox",
    "ListSandboxes",
    "WatchSandbox",
    "StopSandbox",
    "StartSandbox",
    "DeleteSandbox",
    "ExecSandboxInteractive",
    "ImportProviderProfiles",
    "ListProviderProfiles",
    "DeleteProviderProfile",
    "CreateProvider",
    "ListProviders",
    "UpdateProvider",
    "DeleteProvider",
    "DetachSandboxProvider",
];

#[test]
fn the_committed_code_is_what_the_protocol_files_give() {
    let generated = generated();
    let committed = read(&committed());
    let names = |files: &BTreeMap<String, String>| files.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&committed), names(&generated), "files are to be written again");
    for (name, code) in generated {
        assert!(committed[&name] == code, "{name} is to be written again");
    }
}

#[test]
#[ignore = "writes src/protocol"]
fn write_the_code_again() {
    let generated = generated();
    fs::remove_dir_all(committed()).unwrap();
    fs::create_dir(committed()).unwrap();
    for (name, code) in generated {
        fs::write(committed().join(name), code).unwrap();
    }
}

fn committed() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/protocol")
}

/// The files in `folder`: their names, and what they hold.
fn read(folder: &Path) -> BTreeMap<String, String> {
    let files = fs::read_dir(folder).unwrap().map(|file| {
        let file = file.unwrap();
        let held = fs::read_to_string(file.path()).unwrap().replace("\r\n", "\n");
        (file.file_name().into_string().unwrap(), held)
    });
    files.collect()
}

/// What the protocol files give, as [`read`] gives it.
fn generated() -> BTreeMap<String, String> {
    let mut files = protox::Compiler::new([Path::new(env!("CARGO_MANIFEST_DIR")).join("proto")])
        .unwrap()
        .include_imports(true)
        .open_file("openshell.proto")
        .unwrap()
        .file_descriptor_set();
    keep_calls(&mut files);

    let out = tempfile::tempdir().unwrap();
    tonic_prost_build::configure()
        // A gateway in the tests' own process.
        .server_mod_attribute(".", "#[cfg(test)]")
        // What a command reads and writes: not copied once more.
        .bytes(".openshell.v1")
        // It holds tokens: `forge` says what is printed of it.
        .skip_debug([".openshell.datamodel.v1.Provider"])
        .out_dir(out.path())
        .include_file("mod.rs")
        .compile_fds(files)
        .unwrap();
    read(out.path())
}

/// Leaves out of `files` the calls not of [`CALLS`], and the types none of those reach: most of the
/// protocol is the gateway's own business. The comments go too, found by a type's place in its
/// file; the protocol files keep them.
fn keep_calls(files: &mut FileDescriptorSet) {
    let mut reached: Vec<String> = Vec::new();
    for file in &mut files.file {
        file.source_code_info = None;
        for service in &mut file.service {
            service.method.retain(|method| CALLS.contains(&method.name()));
            for method in &service.method {
                reached.extend([method.input_type().to_owned(), method.output_type().to_owned()]);
            }
        }
        file.service.retain(|service| !service.method.is_empty());
    }

    // By the name fields give a type, the names of those its own fields hold.
    let mut holds: HashMap<String, Vec<String>> = HashMap::new();
    for file in &files.file {
        for message in &file.message_type {
            holds.insert(format!(".{}.{}", file.package(), message.name()), held(message));
        }
    }
    let mut kept = HashSet::new();
    while let Some(name) = reached.pop() {
        if kept.insert(name.clone()) {
            reached.extend(holds.get(&name).into_iter().flatten().cloned());
        }
    }
    for file in &mut files.file {
        let package = file.package().to_owned();
        let keeps = |name: &str| kept.contains(&format!(".{package}.{name}"));
        file.message_type.retain(|message| keeps(message.name()));
        file.enum_type.retain(|kind| keeps(kind.name()));
    }
}

/// The types the fields of `message` hold, those of the messages within it (its maps) too.
fn held(message: &DescriptorProto) -> Vec<String> {
    let fields = message.field.iter().map(|field| field.type_name().to_owned());
    fields.chain(message.nested_type.iter().flat_map(held)).collect()
}
