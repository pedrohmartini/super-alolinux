//! Baixa, verifica, compila o pjproject e gera os bindings do pjsua.
//!
//! Variáveis de ambiente opcionais:
//! - `PJPROJECT_TARBALL`: caminho de um tarball local (evita o download; o checksum continua sendo verificado).
//! - `PJPROJECT_PREFIX`: usa um pjproject já instalado nesse prefixo (pula o build).
//! - `PJPROJECT_JOBS`: número de jobs do make (padrão: CPUs disponíveis).

use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "2.18";
const SHA256: &str = "3b5e875d6023e608b3230901cc50b08582d8483a647d0c11578ac29f39101634";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-env-changed=PJPROJECT_TARBALL");
    println!("cargo:rerun-if-env-changed=PJPROJECT_PREFIX");
    println!("cargo:rerun-if-env-changed=PJPROJECT_JOBS");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let prefix = match env::var_os("PJPROJECT_PREFIX") {
        Some(p) => PathBuf::from(p),
        None => build_pjproject(&out),
    };

    link(&prefix);
    generate_bindings(&prefix, &out);
}

fn run(cmd: &mut Command) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("falha ao executar {cmd:?}: {e}"));
    assert!(status.success(), "comando falhou ({status}): {cmd:?}");
}

fn sha256_hex(path: &Path) -> String {
    let data = fs::read(path).unwrap_or_else(|e| panic!("não foi possível ler {path:?}: {e}"));
    Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn build_pjproject(out: &Path) -> PathBuf {
    // O diretório depende da versão, das flags e do config_site: mudar qualquer um recompila.
    let mut h = Sha256::new();
    h.update(format!(
        "{VERSION}|{SHA256}|{CONFIGURE_ARGS:?}|{CONFIG_SITE}"
    ));
    let tag: String = h
        .finalize()
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect();
    let prefix = out.join(format!("install-{tag}"));
    // Já compilado numa execução anterior?
    if prefix.join("lib/pkgconfig/libpjproject.pc").exists() {
        return prefix;
    }

    let tarball = out.join(format!("pjproject-{VERSION}.tar.gz"));
    match env::var_os("PJPROJECT_TARBALL") {
        Some(p) => {
            fs::copy(&p, &tarball).expect("copiar PJPROJECT_TARBALL");
        }
        None => {
            let url =
                format!("https://github.com/pjsip/pjproject/archive/refs/tags/{VERSION}.tar.gz");
            run(Command::new("curl")
                .args([
                    "--fail",
                    "--location",
                    "--silent",
                    "--show-error",
                    "--proto",
                    "=https",
                    "-o",
                ])
                .arg(&tarball)
                .arg(&url));
        }
    }
    let got = sha256_hex(&tarball);
    assert_eq!(
        got, SHA256,
        "checksum do pjproject {VERSION} não confere (esperado {SHA256}, obtido {got})"
    );

    let src_root = out.join("src");
    let _ = fs::remove_dir_all(&src_root);
    fs::create_dir_all(&src_root).unwrap();
    run(Command::new("tar")
        .arg("-xzf")
        .arg(&tarball)
        .arg("-C")
        .arg(&src_root));
    let src = src_root.join(format!("pjproject-{VERSION}"));

    fs::write(src.join("pjlib/include/pj/config_site.h"), CONFIG_SITE).expect("config_site.h");

    let jobs = env::var("PJPROJECT_JOBS")
        .ok()
        .or_else(|| {
            std::thread::available_parallelism()
                .ok()
                .map(|n| n.get().to_string())
        })
        .unwrap_or_else(|| "2".into());

    run(Command::new("./configure")
        .current_dir(&src)
        .env("CFLAGS", "-fPIC -O2")
        .env("CXXFLAGS", "-fPIC -O2")
        .arg(format!("--prefix={}", prefix.display()))
        .args(CONFIGURE_ARGS));
    run(Command::new("make").current_dir(&src).arg("dep"));
    run(Command::new("make")
        .current_dir(&src)
        .arg(format!("-j{jobs}")));
    run(Command::new("make").current_dir(&src).arg("install"));
    prefix
}

const CONFIGURE_ARGS: &[&str] = &[
    "--disable-video",
    "--disable-sdl",
    "--disable-ffmpeg",
    "--disable-v4l2",
    "--disable-openh264",
    "--disable-vpx",
    "--disable-libyuv",
    "--disable-upnp",
    "--disable-opencore-amr",
    "--disable-silk",
    "--disable-bcg729",
    // Cancelamento de eco/supressão de ruído do WebRTC (AEC3 exige g++ com C++17).
    "--enable-libwebrtc-aec3",
    "--with-opus=/usr",
    "--with-ssl=/usr",
];

/// Ajustes do pjproject para o softphone (aplicados via config_site.h).
const CONFIG_SITE: &str = "\
#define PJ_HAS_IPV6 1
#define PJMEDIA_HAS_VIDEO 0
#define PJMEDIA_HAS_WEBRTC_AEC 1
#define PJSUA_MAX_CALLS 8
#define PJSUA_MAX_ACC 8
/* Nomes de dispositivo do PipeWire (`pipewire:NODE=alsa_output.usb-...`) passam de 64. */
#define PJMEDIA_AUD_DEV_INFO_NAME_LEN 256
";

fn pkg_config(prefix: &Path, args: &[&str]) -> String {
    let out = Command::new("pkg-config")
        .env("PKG_CONFIG_PATH", prefix.join("lib/pkgconfig"))
        .args(args)
        .arg("libpjproject")
        .output()
        .expect("pkg-config não encontrado");
    assert!(
        out.status.success(),
        "pkg-config falhou: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn link(prefix: &Path) {
    // --static inclui as dependências privadas (ssl, opus, alsa, uuid...).
    let libs = pkg_config(prefix, &["--static", "--libs"]);
    let libdir = prefix.join("lib");
    for tok in libs.split_whitespace() {
        if let Some(p) = tok.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={p}");
        } else if let Some(l) = tok.strip_prefix("-l") {
            // Bibliotecas do próprio pjproject (têm .a no prefixo) são estáticas; o resto, do sistema.
            let kind = if libdir.join(format!("lib{l}.a")).exists() {
                "static"
            } else {
                "dylib"
            };
            println!("cargo:rustc-link-lib={kind}={l}");
        }
    }
}

fn generate_bindings(prefix: &Path, out: &Path) {
    let cflags = pkg_config(prefix, &["--cflags"]);
    let wrapper = Path::new(env!("CARGO_MANIFEST_DIR")).join("wrapper.h");
    let bindings = bindgen::Builder::default()
        .header(wrapper.to_string_lossy())
        .clang_args(cflags.split_whitespace())
        .allowlist_function("pj(sua|lib|media|sip|nath)?_.*")
        .allowlist_type("pj(sua|lib|media|sip|nath)?_.*")
        .allowlist_var("PJ(SUA|SIP|MEDIA|LIB)?_.*")
        .derive_default(true)
        .layout_tests(false)
        .generate_comments(false)
        .generate()
        .expect("falha ao gerar bindings");
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("escrever bindings.rs");
}
