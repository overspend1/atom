fn main() {
    let style = std::env::var("ATOM_APP_STYLE").unwrap_or_else(|_| "fluent-dark".into());
    slint_build::compile_with_config("ui/app.slint", slint_build::CompilerConfiguration::new().with_style(style)).unwrap();
}
