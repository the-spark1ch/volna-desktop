fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/volna.ico");
        res.set("ProductName", "VOLNA");
        res.set("FileDescription", "Volna — клиент Яндекс Музыки");
        let _ = res.compile();
    }
}
