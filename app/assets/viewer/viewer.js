// O que as páginas do Visor fazem: ir à linha citada, ampliar a imagem e desenhar.
const line = document.getElementById(location.hash.slice(1));
if (line) {
  line.classList.add("aqui");
  line.scrollIntoView({ block: "center" });
}

const picture = document.querySelector("img");
if (picture) {
  picture.addEventListener("click", () => picture.parentElement.classList.toggle("inteira"));
}

for (const media of document.querySelectorAll("img, video, audio")) {
  media.addEventListener("error", () => window.chrome.webview.postMessage("falhou"));
}

async function draw() {
  const place = document.getElementById("desenho");
  if (!place) return;
  const { language } = place.dataset;
  const code = place.textContent;
  place.textContent = "";
  try {
    if (language === "mermaid") {
      const theme = document.body.classList.contains("claro") ? "default" : "dark";
      mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme, suppressErrorRendering: true });
      place.innerHTML = (await mermaid.render("figura", code)).svg;
    } else {
      katex.render(code, place, { displayMode: true, output: "mathml", trust: false });
    }
  } catch (error) {
    document.getElementById("motivo").textContent = String(error.message ?? error);
    document.getElementById("falha").hidden = false;
    place.remove();
  }
}
draw();
