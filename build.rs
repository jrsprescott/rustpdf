use embed_manifest::{embed_manifest, new_manifest};
use std::path::PathBuf;
use std::{env, fs};

fn main() {
    // El manifiesto activa los controles modernos de Windows y el DPI por monitor.
    embed_manifest(new_manifest("RustPDF")).expect("no se pudo incrustar el manifiesto");
    embed_resource::compile("recursos/rustpdf.rc", embed_resource::NONE)
        .manifest_required()
        .expect("no se pudo incrustar el icono");
    println!("cargo:rerun-if-changed=recursos");

    // Deja pdfium.dll junto al ejecutable: OUT_DIR está en <perfil>/build/..., con más o menos
    // niveles según la versión de cargo.
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo define OUT_DIR"));
    let build_dir = out.ancestors().find(|p| p.ends_with("build")).expect("OUT_DIR está dentro de build");
    let profile_dir = build_dir.parent().expect("build está dentro de la carpeta del perfil");
    fs::copy("vendor/pdfium/pdfium.dll", profile_dir.join("pdfium.dll")).expect("no se pudo copiar pdfium.dll");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=vendor/pdfium/pdfium.dll");
}
