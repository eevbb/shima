//! On Windows, gives the program its icon (`icon/icon.ico`).

fn main() {
    println!("cargo:rerun-if-changed=icon");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("icon/icon.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("the icon couldn't be built in");
    }
}
