//! Builds the vendored Signalsmith Stretch (MIT) through its small C wrapper.
fn main() {
    println!("cargo:rerun-if-changed=vendor/signalsmith/wrapper.cpp");
    println!("cargo:rerun-if-changed=vendor/signalsmith/wrapper.h");
    cc::Build::new()
        .file("vendor/signalsmith/wrapper.cpp")
        .include("vendor/signalsmith/signalsmith-stretch")
        .include("vendor/signalsmith")
        .cpp(true)
        .std("c++14")
        .opt_level(3)
        .flag_if_supported("/fp:fast")
        .flag_if_supported("/EHsc")
        .compile("signalsmith-stretch");
}
