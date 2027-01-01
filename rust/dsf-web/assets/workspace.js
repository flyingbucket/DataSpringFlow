import { edge, options, palette } from "./network.js";

let network;
let request;
function render(container, graph) {
    network?.destroy();
    const colors = palette();
    const nodes = graph.nodes.map(({ id, owner, status, last_verified_at, last_verify_mode, busy_status }) => {
        const check = last_verified_at ? [status, last_verify_mode, new Date(last_verified_at * 1000).toLocaleString()].join(" · ") : "Unverified";
        if (busy_status !== "free") status = "busy";
        const accent = status.startsWith("busy") ? colors.busy : colors[status] || colors.unverified;
        const color = { background: colors.surface, border: accent };
        return {
            id, label: id + "\n" + owner + "\n" + check, shape: "box", margin: 12,
            borderWidth: id === container.dataset.id ? 3 : 1.5,
            color: { ...color, highlight: color, hover: color },
        };
    });
    const edges = graph.edges.map(({ source, target }) => edge(target, source));
    const config = options(colors);
    config.layout = { hierarchical: { direction: "UD", sortMethod: "directed", nodeSpacing: 380, levelSeparation: 145 } };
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
    const scope = container.dataset.global === "true" ? {global:true} : {};
    for (const link of document.querySelectorAll(".sidebar-item")) {
        if (new URL(link.href).searchParams.get("id") === id) link.setAttribute("aria-current", "true");
        else link.removeAttribute("aria-current");
    }
    const active = document.querySelector(".sidebar-item[aria-current]");
    if (active) active.scrollIntoView({ block: "nearest", container: "nearest" });
    request?.abort();
    request = new AbortController();
    const { signal } = request;
    const date = t => new Date(t * 1000).toLocaleString();
    for (const time of document.querySelectorAll("time[data-epoch]")) {
        if (+time.dataset.epoch) time.textContent = date(+time.dataset.epoch);
    }
    const form = document.querySelector("#verify-form");
    const result = document.querySelector("#verify-result");
    const diff = document.querySelector("#verify-diff");
    let graph;
    // The panel brings its lineage along. The server is asked only when it
    // could not, and after a verification, which changes what is recorded.
    let recorded = document.querySelector("#dag-data");
    async function reload() {
        if (recorded) {
            graph = JSON.parse(recorded.textContent);
            recorded = null;
        } else {
            const response = await fetch("/api/dependencies?" + new URLSearchParams({root_id:id,...scope}), { signal });
            if (!response.ok) throw new Error("Could not load the recorded lineage.");
            graph = await response.json();
        }
        if (!container.isConnected) return;
        render(container, graph);
        const root = graph.nodes.find(node => node.id === id);
        if (root?.last_verified_at) {
            document.querySelector("#last-verified").textContent = [root.status, root.last_verify_mode, date(root.last_verified_at)].join(" · ");
        }
    }
    document.addEventListener("themechange", () => { if (graph) render(container, graph); }, { signal });
    form.onsubmit = async event => {
        event.preventDefault();
        const button = form.querySelector("button");
        const mode = form.elements.mode.value;
        button.disabled = true;
        diff.hidden = true;
        result.textContent = "Verifying this dataset and its dependencies…";
        try {
            const response = await fetch("/api/verify?" + new URLSearchParams({ id, mode, ...scope }), { method: "POST", signal });
            const data = await response.json();
            if (!response.ok) throw new Error(data.error || "Verification failed.");
            result.textContent = [data.status, data.mode, ...data.dep_status.map((s, i) => "Upstream " + (i + 1) + " · " + s)].join(" · ");
            if (data.diff) {
                diff.textContent = JSON.stringify(data.diff, null, 2);
                diff.hidden = false;
            }
            await reload();
        } catch (e) {
            if (!signal.aborted) result.textContent = e.message;
        } finally {
            button.disabled = false;
        }
    };
    try {
        await reload();
    } catch (error) {
        if (signal.aborted) return;
        container.textContent = "Could not load this lineage. Check the registered dependencies.";
        container.classList.add("empty");
    }
}

document.addEventListener("htmx:afterSwap", event => {
    if (event.target.id === "detailed-panel") loadPanel();
});
// A page opened on a dataset has its panel already.
loadPanel();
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
