fn main() {
    // Link against Fraunhofer FDK AAC for AAC-ELD microphone decoding (48 kHz mono).
    println!("cargo:rustc-link-lib=fdk-aac");
}
