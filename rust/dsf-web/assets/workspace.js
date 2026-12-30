import { edge, options, palette } from "./network.js";

let network;
let request;
function render(container, graph) {
    network?.destroy();
    const colors = palette();
    const nodes = graph.nodes.map(({ id, owner, status }) => {
        const accent = status.startsWith("busy") ? colors.busy : colors[status] || colors.unverified;
        const color = { background: colors.surface, border: accent };
        return {
            id, label: id + "\n" + owner, shape: "box", margin: 12,
            borderWidth: id === container.dataset.id ? 3 : 1.5,
            color: { ...color, highlight: color, hover: color },
        };
    });
    const edges = graph.edges.map(({ source, target }) => edge(target, source));
    const config = options(colors);
    config.layout = { hierarchical: { direction: "UD", sortMethod: "directed", nodeSpacing: 270, levelSeparation: 115 } };
    config.physics = false;
    config.edges.smooth = { type: "cubicBezier", forceDirection: "vertical" };
    network = new vis.Network(container, { nodes, edges }, config);
    network.on("click", ({ nodes }) => {
        if (nodes.length) location.href = "/workspace?id=" + encodeURIComponent(nodes[0]);
    });
}

async function loadPanel() {
    const container = document.querySelector("#dag-network");
    if (!container) return;
    const id = container.dataset.id;
    for (const link of document.querySelectorAll(".sidebar-item")) {
        if (new URL(link.href).searchParams.get("id") === id) link.setAttribute("aria-current", "true");
        else link.removeAttribute("aria-current");
    }
    const active = document.querySelector(".sidebar-item[aria-current]");
    if (active) active.scrollIntoView({ block: "nearest", container: "nearest" });
    request?.abort();
    request = new AbortController();
    const { signal } = request;
    try {
        const response = await fetch("/api/dependencies?root_id=" + encodeURIComponent(id), { signal });
        if (!response.ok) throw new Error("Verification failed");
        const graph = await response.json();
        if (!container.isConnected) return;
        render(container, graph);
        document.addEventListener("themechange", () => render(container, graph), { signal });
    } catch (error) {
        if (signal.aborted) return;
        container.textContent = "Could not verify this lineage. Check the dataset paths and registered dependencies.";
        container.classList.add("empty");
    }
}

document.addEventListener("htmx:afterSwap", event => {
    if (event.target.id === "detailed-panel") loadPanel();
});
document.addEventListener("htmx:beforeCleanupElement", event => {
    if (event.detail.elt.id === "dag-network") {
        request?.abort();
        network?.destroy();
        network = null;
    }
});
function showError(event) {
    const { target, xhr } = event.detail;
    if (target.id === "detailed-panel") {
        request?.abort();
        network?.destroy();
        network = null;
    }
    const message = document.createElement("p");
    message.className = "empty";
    message.textContent = xhr.status === 404 ? "Dataset not found in this registry." : "Unable to load data. Please try again.";
    target.replaceChildren(message);
}
document.addEventListener("htmx:responseError", showError);
document.addEventListener("htmx:sendError", showError);
