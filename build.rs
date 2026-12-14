fn main() {
    #[cfg(feature = "window-server")]
    println!("cargo:rustc-link-search=framework=/System/Library/PrivateFrameworks");
}
