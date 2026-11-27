//! `cargo run -p uniffi-bindgen -- generate --language kotlin --out-dir <dir> <libtabula_mobile.so>`
//! scripts/build-android-core.sh가 부름.

fn main() {
    uniffi::uniffi_bindgen_main()
}
