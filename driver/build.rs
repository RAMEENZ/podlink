//! Links the driver against the WDK and generates bindings to the Bluetooth
//! profile driver headers, which wdk-sys does not cover. Generating them from
//! the real headers keeps every structure layout exact.

use wdk_build::{ApiSubset, BuilderExt, Config, ConfigError};

fn main() -> Result<(), ConfigError> {
    let config = Config::from_env_auto()?;
    let headers = config.bindgen_header_contents([ApiSubset::Base, ApiSubset::Wdf])?
        + "#include <bthdef.h>\n#include <bthioctl.h>\n#include <bthsdpdef.h>\n#include <sdpnode.h>\n#include <bthddi.h>\n";
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("bth.rs");
    bindgen::Builder::wdk_default(&config)?
        .header_contents("bth-input.h", &headers)
        .allowlist_file("(?i).*bth(def|ioctl|ddi|sdpdef)\\.h")
        .allowlist_file("(?i).*sdpnode\\.h")
        // Everything else comes from wdk-sys, in scope where the bindings are included.
        .allowlist_recursively(false)
        .generate()
        .expect("Bluetooth bindings should generate")
        .write_to_file(&out)
        .map_err(|e| wdk_build::IoError::with_path(&out, e))?;
    config.configure_binary_build()
}
