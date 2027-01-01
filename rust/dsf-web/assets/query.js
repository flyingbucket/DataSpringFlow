// The query box. The server parses the text and runs it; this page only sends
// the text and shows what comes back.
document.addEventListener("DOMContentLoaded", () => {
    const box = document.querySelector("#query-text");
    const button = document.querySelector("#query-run");
    const status = document.querySelector("#query-status");
    const error = document.querySelector("#query-error");
    const result = document.querySelector("#query-result");
    const stored = "dsf-query";

    // A link can carry a query; otherwise the last one typed comes back.
    const linked = new URLSearchParams(location.search).get("q");
    try {
        const kept = linked ?? localStorage.getItem(stored);
        if (kept) box.value = kept;
    } catch { /* Storage may be disabled. */ }

    // The character the server points at, as an offset into the text.
    function offset(text, line, column) {
        const lines = text.split("\n").slice(0, line - 1);
        const before = lines.reduce((sum, each) => sum + each.length + 1, 0);
        return before + [...(text.split("\n")[line - 1] ?? "")].slice(0, column - 1).join("").length;
    }

    // Columns that hold Unix seconds, in datasets and, with a prefix, in files.
    const moment = column => /(^|\.)(created_at|updated_at|last_verified_at|mtime)$/.test(column);

    function cell(value, column) {
        const td = document.createElement("td");
        if (value === null) {
            td.className = "null";
            td.textContent = "—";
        } else if (typeof value === "number" && moment(column)) {
            // Shown in the reader's own zone; the number stays within reach.
            td.textContent = new Date(value * 1000).toLocaleString();
            td.title = `${value} (Unix seconds)`;
        } else if (typeof value === "number") {
            td.className = "number";
            td.textContent = value.toLocaleString();
        } else if (typeof value === "string" && (column === "id" || column === "dataset.id")) {
            const link = document.createElement("a");
            link.href = "/workspace?id=" + encodeURIComponent(value);
            link.textContent = value;
            td.append(link);
        } else if (typeof value === "string") {
            td.textContent = value;
        } else {
            // Objects and arrays can be long; they scroll inside the cell.
            const json = document.createElement("div");
            json.className = "json";
            json.textContent = JSON.stringify(value, null, 1);
            td.append(json);
        }
        return td;
    }

    function show({ columns, rows, total, seconds }) {
        const head = document.createElement("tr");
        columns.forEach((column, i) => {
            const th = document.createElement("th");
            th.textContent = column;
            // A heading sits over its numbers.
            if (!moment(column) && rows.some(row => typeof row[i] === "number")) th.className = "number";
            head.append(th);
        });
        result.querySelector("thead").replaceChildren(head);
        result.querySelector("tbody").replaceChildren(...rows.map(row => {
            const tr = document.createElement("tr");
            tr.append(...row.map((value, i) => cell(value, columns[i])));
            return tr;
        }));
        result.hidden = false;
        const shown = rows.length < total ? `first ${rows.length.toLocaleString()} of ` : "";
        status.textContent = `${shown}${total.toLocaleString()} row${total === 1 ? "" : "s"} · ${seconds.toFixed(2)} s`;
    }

    function refuse({ message, line, column }) {
        error.textContent = line ? `Line ${line}, column ${column}: ${message}` : message;
        error.hidden = false;
        status.textContent = "";
        // An older result under a new error would look like its answer.
        result.hidden = true;
        if (line) {
            const at = offset(box.value, line, column);
            box.focus();
            box.setSelectionRange(at, Math.min(at + 1, box.value.length));
        }
    }

    let running = false;
    async function run() {
        const text = box.value;
        if (running || !text.trim()) return;
        running = true;
        button.disabled = true;
        error.hidden = true;
        status.textContent = "Running…";
        try { localStorage.setItem(stored, text); } catch { /* Session only. */ }
        // Short queries go into the address, so the page can be shared and reloaded.
        const address = new URL(location.href);
        if (text.length <= 1500) address.searchParams.set("q", text);
        else address.searchParams.delete("q");
        history.replaceState(null, "", address);
        try {
            // A query only reads, so it is asked for with GET, which every proxy
            // lets through. Only a text too long for an address goes in a body.
            const asked = "/api/query?" + new URLSearchParams({ q: text });
            const long = asked.length > 6000;
            const response = await (long ? fetch("/api/query", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ text }),
            }) : fetch(asked));
            const answer = await response.json().catch(() => null);
            if (response.ok && answer) show(answer);
            else if (answer?.message) refuse(answer);
            else if (long) refuse({ message: `This query is too long to send through this address (the server answered ${response.status}). Shorten it.` });
            else refuse({ message: `The server answered ${response.status}.` });
        } catch {
            refuse({ message: "The server could not be reached." });
        } finally {
            running = false;
            button.disabled = false;
        }
    }

    button.addEventListener("click", run);
    box.addEventListener("keydown", event => {
        if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            run();
        }
    });
    if (linked) run();
});
