fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/velox.ico");
        res.set("ProductName", "Velox");
        res.set(
            "FileDescription",
            "Fast OS-aware cross-platform file transfer utility",
        );
        res.compile()
            .expect("failed to compile Windows icon resource");
    }
}
