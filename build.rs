//! Embeds the application icon into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        if let Err(err) = winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()
        {
            println!("cargo:warning=could not embed the Windows icon: {err}");
        }
    }
}
