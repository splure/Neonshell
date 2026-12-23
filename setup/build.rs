//! Packs the programs to install, which must be built first: see `setup/build.sh`.

use std::path::Path;
use std::{env, fs};

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/>
</requestedPrivileges></security></trustInfo>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=../window/assets/icon.ico");
    println!("cargo:rerun-if-env-changed=NEONSHELL_FILES");
    let out = env::var("OUT_DIR").unwrap();
    for name in ["neonshell.exe", "neonshell-window.exe", "ncmd.exe"] {
        let target = Path::new(&out).join(name);
        if let Ok(dir) = env::var("NEONSHELL_FILES") {
            let source = Path::new(&dir).join(name);
            println!("cargo:rerun-if-changed={}", source.display());
            fs::copy(&source, target).unwrap_or_else(|err| panic!("{}: {err}", source.display()));
        } else {
            // Still builds, for tests and clippy, but refuses to install.
            fs::write(target, "").unwrap();
        }
    }

    let mut resource = winresource::WindowsResource::new();
    // Without a manifest Windows sees "setup" in the name and asks for admin rights at once.
    resource.set_icon("../window/assets/icon.ico").set_manifest(MANIFEST);
    resource.compile().unwrap();
}
