// File 0 is served at serves/0 of this session, relative to this page's own address.
fetch(new URL("../file/0", location.href)).then((r) => r.text()).then((t) => (document.getElementById("file").textContent = t));
document.getElementById("ask").onclick = () => parent.postMessage({ message: "hello" }, "*");
addEventListener("message", (e) => e.data && typeof e.data.reply === "string" && (document.getElementById("reply").textContent = e.data.reply));
