#[allow(dead_code)]
#[path = "src/icon_art.rs"]
mod icon_art;
#[allow(dead_code)]
#[path = "src/pe_rsrc.rs"]
mod pe_rsrc;

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/icon_art.rs");
    println!("cargo:rerun-if-changed=src/pe_rsrc.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let size = 32u32;
    let rgba = icon_art::render_icon_rgba(size, icon_art::IconTheme::Idle);
    let dib = icon_art::build_dib_icon_resource(&rgba, size, size);
    let group_icon = icon_art::build_group_icon_resource(size as u8, size as u8, dib.len() as u32, 1);

    let items = vec![
        pe_rsrc::ResourceItem {
            res_type: pe_rsrc::RT_ICON,
            res_id: 1,
            lang: pe_rsrc::LANG_EN_US,
            data: dib,
        },
        pe_rsrc::ResourceItem {
            res_type: pe_rsrc::RT_GROUP_ICON,
            res_id: 1,
            lang: pe_rsrc::LANG_EN_US,
            data: group_icon,
        },
        pe_rsrc::ResourceItem {
            res_type: pe_rsrc::RT_MANIFEST,
            res_id: 1,
            lang: pe_rsrc::LANG_EN_US,
            data: pe_rsrc::DEFAULT_MANIFEST_XML.as_bytes().to_vec(),
        },
    ];

    let coff = pe_rsrc::build_coff_rsrc_object(&items);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let obj_path = out_dir.join("dual_audio_rsrc.o");
    fs::write(&obj_path, coff).expect("failed to write dual_audio_rsrc.o");

    println!("cargo:rustc-link-arg-bin=DualAudio={}", obj_path.display());
}
