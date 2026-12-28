#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SX_PATH: &str = "src/mark_policy/mark_policy.sx";
const LOCK_PATH: &str = "src/mark_policy/mark_policy.lock";
const EXPECTED_FNS: usize = 10;

const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let b = &chunk[i * 4..i * 4 + 4];
            w[i] = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K256[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

fn read_lock_hash(lock_text: &str) -> String {
    for line in lock_text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("mark_policy.sx=") {
            return rest.trim().to_string();
        }
    }
    panic!("missing mark_policy.sx hash in {LOCK_PATH}");
}

fn strip_return_type(sig: &str) -> (String, String) {
    let (head, ret) = sig
        .split_once("->")
        .unwrap_or_else(|| panic!("missing return type in: {sig}"));
    let head = head.trim();
    let (name, args_part) = head
        .split_once('(')
        .unwrap_or_else(|| panic!("missing '(' in: {sig}"));
    let args = args_part
        .strip_suffix(')')
        .unwrap_or_else(|| panic!("missing ')' in: {sig}"));
    (format!("{}({args})", name.trim()), ret.trim().to_string())
}

fn emit_rust(sx_src: &str) -> (String, usize) {
    let mut out = String::from("// GENERATED from src/mark_policy/mark_policy.sx by build.rs\n\n");
    let lines: Vec<&str> = sx_src.lines().collect();
    let mut i = 0;
    let mut count = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(rest) = trimmed.strip_prefix("fn ") {
            let sig = rest
                .strip_suffix('{')
                .unwrap_or_else(|| panic!("expected '{{' on fn line: {trimmed}"))
                .trim();
            let (name_args, ret_ty) = strip_return_type(sig);
            out.push_str(&format!("pub(crate) const fn {name_args} -> {ret_ty} {{\n"));
            i += 1;
            let mut depth: i32 = 1;
            while i < lines.len() && depth > 0 {
                let raw = lines[i];
                let code = raw.split("//").next().unwrap_or("");
                for ch in code.chars() {
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                }
                if depth > 0 {
                    out.push_str(raw);
                    out.push('\n');
                }
                i += 1;
            }
            if depth != 0 {
                panic!("unbalanced braces in {SX_PATH}");
            }
            out.push_str("}\n\n");
            count += 1;
            continue;
        }
        i += 1;
    }
    (out, count)
}

fn verify_with_silexc(silexc: &str, out_dir: &Path) {
    let obj = out_dir.join("mark_policy_verify.o");
    // Object emission checks lowering; translation validation requires an archive.
    let status = Command::new(silexc)
        .args(["build", SX_PATH, "--emit=obj", "--prove", "-o"])
        .arg(&obj)
        .status()
        .expect("run SILEXC object verification");
    assert!(status.success(), "SILEXC object verification failed");
    let output = Command::new(silexc)
        .args([
            "build",
            SX_PATH,
            "--emit",
            "staticlib",
            "--prove",
            "--tv",
            "-o",
        ])
        .arg(out_dir.join("mark_policy_verify.a"))
        .output()
        .unwrap_or_else(|e| panic!("failed to run SILEXC={silexc}: {e}"));
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        panic!("SILEXC proof/tv failed:\n{combined}");
    }
    let want = format!("tv={EXPECTED_FNS}/{EXPECTED_FNS}(structural=0)");
    if !combined.contains(&want) {
        panic!("SILEXC missing `{want}` in output:\n{combined}");
    }
}

fn emit_mark_policy() {
    println!("cargo:rerun-if-changed={SX_PATH}");
    println!("cargo:rerun-if-changed={LOCK_PATH}");
    println!("cargo:rerun-if-env-changed=SILEXC");

    let sx_bytes = fs::read(SX_PATH).unwrap_or_else(|e| panic!("read {SX_PATH}: {e}"));
    let lock_text =
        fs::read_to_string(LOCK_PATH).unwrap_or_else(|e| panic!("read {LOCK_PATH}: {e}"));
    let actual_hash = sha256_hex(&sx_bytes);
    let expected_hash = read_lock_hash(&lock_text);
    if actual_hash != expected_hash {
        panic!("SHA-256 lock mismatch for {SX_PATH}: expected {expected_hash}, got {actual_hash}");
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    if let Ok(silexc) = env::var("SILEXC") {
        let silexc = silexc.trim();
        if !silexc.is_empty() {
            verify_with_silexc(silexc, &out_dir);
        }
    }

    let sx_src = std::str::from_utf8(&sx_bytes).expect("mark_policy.sx must be valid UTF-8");
    let (rust_code, count) = emit_rust(sx_src);
    if count != EXPECTED_FNS {
        panic!("expected {EXPECTED_FNS} functions in {SX_PATH}, found {count}");
    }
    let dst = out_dir.join("mark_policy_gen.rs");
    fs::write(&dst, rust_code).unwrap_or_else(|e| panic!("write {}: {e}", dst.display()));
}

fn main() {
    emit_mark_policy();

    // Prefer explicit CI/platform injection, else git HEAD when building from a checkout.
    let sha = env::var("GIT_SHA")
        .or_else(|_| env::var("SOURCE_COMMIT"))
        .or_else(|_| env::var("SYLPHX_GIT_COMMIT_SHA"))
        .or_else(|_| env::var("SYLPHX_GIT_SHA"))
        .or_else(|_| env::var("COMMIT_SHA"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()
                .and_then(|o| {
                    if o.status.success() {
                        String::from_utf8(o.stdout).ok()
                    } else {
                        None
                    }
                })
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "unknown".into());

    println!("cargo:rustc-env=MARK_GIT_SHA={sha}");
    println!("cargo:rerun-if-env-changed=GIT_SHA");
    println!("cargo:rerun-if-env-changed=SOURCE_COMMIT");
    println!("cargo:rerun-if-env-changed=SYLPHX_GIT_COMMIT_SHA");
    println!("cargo:rerun-if-env-changed=SYLPHX_GIT_SHA");
    println!("cargo:rerun-if-env-changed=COMMIT_SHA");
    println!("cargo:rerun-if-changed=.git/HEAD");
}
