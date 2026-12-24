// File 0 is served at serves/0 of this session, relative to this page's own address.
fetch(new URL("../file/0", location.href)).then((r) => r.text()).then((t) => (document.getElementById("file").textContent = t));
// The message "blocks" asks the plugin to switch back to its table.
document.getElementById("table").onclick = () => parent.postMessage({ message: "blocks" }, "*");
