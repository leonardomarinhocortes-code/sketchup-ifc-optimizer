// Embute o ícone e os dados de versão (Propriedades > Detalhes) no LimpadorIFC.exe.
fn main() {
    println!("cargo:rerun-if-changed=icone/icone.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("icone/icone.ico")
            .set("FileDescription", "Limpador IFC (SketchUp e Revit)")
            .set("ProductName", "Limpador IFC")
            .set("CompanyName", "MC Engenharia")
            .set("LegalCopyright", "Licença MIT")
            .set("OriginalFilename", "LimpadorIFC.exe")
            .set_language(0x0416); // português (Brasil)
        res.compile().expect("falha ao embutir o ícone no executável");
    }
}
