//! `componentize <core.wasm> <component.wasm>`: a plugin's core module made a component.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, from, to] = a.as_slice() else {
        eprintln!("usage: componentize <core.wasm> <component.wasm>");
        std::process::exit(2);
    };
    let core = std::fs::read(from).expect("read the core module");
    let c = wit_component::ComponentEncoder::default()
        .module(&core)
        .expect("module")
        .validate(true)
        .encode()
        .expect("encode");
    std::fs::write(to, c).expect("write the component");
}
