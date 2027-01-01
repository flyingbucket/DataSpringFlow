// Conditions assembled from rows, written out as a pydsf query. The rows never
// run anything themselves: they produce text for the query box.
(() => {
    const COMPARISONS = [
        ["eq", "is", "=="], ["ne", "is not", "!="],
        ["gt", "greater than", ">"], ["ge", "at least", ">="],
        ["lt", "less than", "<"], ["le", "at most", "<="],
        ["starts", "starts with"], ["has", "list contains"], ["in", "is one of"],
        ["null", "is empty"], ["notnull", "is not empty"],
    ];
    const WITHOUT_VALUE = ["null", "notnull"];

    // A Python string literal. JSON's escapes are all ones Python reads the same way.
    const text = value => JSON.stringify(String(value));

    // The constant a typed value stands for, given what the field holds.
    // Returns pydsf text, or throws with what is wrong.
    function literal(typed, kind) {
        const value = typed.trim();
        if (!value) throw new Error("a value is needed");
        const quoted = /^"(.*)"$|^'(.*)'$/s.exec(value);
        const number = /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(value);
        const day = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
        if (kind === "text") return text(quoted ? quoted[1] ?? quoted[2] : value);
        if (kind === "number") {
            if (!number) throw new Error(`${value} is not a number`);
            return String(Number(value));
        }
        if (kind === "time") {
            // Times are Unix seconds; a day means its midnight in UTC, as date() does.
            if (day) return `date(${+day[1]}, ${+day[2]}, ${+day[3]})`;
            if (number) return String(Number(value));
            throw new Error(`${value} is not a date; write YYYY-MM-DD`);
        }
        if (kind === "bool") {
            if (/^true$/i.test(value)) return "True";
            if (/^false$/i.test(value)) return "False";
            throw new Error(`${value} is neither true nor false`);
        }
        // Metadata of any kind: quotes force text, otherwise the value decides.
        if (quoted) return text(quoted[1] ?? quoted[2]);
        if (number) return String(Number(value));
        if (/^true$/i.test(value)) return "True";
        if (/^false$/i.test(value)) return "False";
        return text(value);
    }

    // One row as a pydsf condition.
    function condition({ column, comparison, value = "", kind = "mixed" }) {
        if (!column.trim()) throw new Error("choose a field");
        const col = `col(${text(column.trim())})`;
        const each = kind === "array" ? "mixed" : kind;
        switch (comparison) {
            case "null": return `${col}.is_null()`;
            case "notnull": return `~${col}.is_null()`;
            case "starts":
                if (!value) throw new Error("a value is needed");
                return `${col}.starts_with(${text(value)})`;
            case "has": return `${col}.contains(${literal(value, "mixed")})`;
            case "in": {
                const values = value.split(",").filter(part => part.trim()).map(part => literal(part, each));
                if (!values.length) throw new Error("a value is needed");
                return `${col}.is_in([${values.join(", ")}])`;
            }
            default: {
                const found = COMPARISONS.find(each => each[0] === comparison);
                if (!found?.[2]) throw new Error("choose a comparison");
                return `${col} ${found[2]} ${literal(value, each)}`;
            }
        }
    }

    // The query for some conditions, all of which or any of which must hold.
    function compose(conditions, any = false) {
        if (!conditions.length) return "svc.datasets()";
        if (conditions.length === 1) return `svc.datasets().filter(${conditions[0]})`;
        // Each comparison goes in parentheses: | binds tighter than == in Python.
        const lines = any
            ? conditions.map((each, i) => `    ${i ? "| " : ""}(${each})`)
            : conditions.map(each => `    ${each},`);
        return `svc.datasets().filter(\n${lines.join("\n")}\n)`;
    }

    // Available to the tests; harmless on the page.
    globalThis.dsfBuilder = { literal, condition, compose };
    if (typeof document === "undefined") return;

    document.addEventListener("DOMContentLoaded", async () => {
        const builder = document.querySelector("#builder");
        if (!builder) return;
        const rows = builder.querySelector("#builder-rows");
        const template = builder.querySelector("#builder-row");
        const problem = builder.querySelector("#builder-problem");
        const offered = builder.querySelector("#builder-fields");
        const box = document.querySelector("#query-text");
        const kinds = new Map();
        let lists = 0;

        const response = await fetch("/api/query/fields").catch(() => null);
        for (const field of response?.ok ? await response.json() : []) {
            kinds.set(field.column, field.kind);
            const option = document.createElement("option");
            option.value = field.column;
            option.label = field.datasets === null ? field.kind : `${field.kind} · ${field.datasets.toLocaleString()} datasets`;
            offered.append(option);
        }

        // The values a field takes, most frequent first, as suggestions.
        async function suggest(row) {
            const column = row.querySelector(".field").value.trim();
            const list = row.querySelector("datalist");
            list.replaceChildren();
            if (!kinds.has(column) || ["array", "time"].includes(kinds.get(column))) return;
            const query = `svc.datasets().group_by(v=col(${text(column)})).agg(n=count())`;
            const answer = await fetch("/api/query", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ text: query }),
            }).then(r => r.ok ? r.json() : null).catch(() => null);
            // The reader may have moved on to another field meanwhile.
            if (!answer || row.querySelector(".field").value.trim() !== column) return;
            const values = answer.rows.filter(([value]) => value !== null && typeof value !== "object");
            values.sort((a, b) => b[1] - a[1]);
            for (const [value, count] of values.slice(0, 50)) {
                const option = document.createElement("option");
                option.value = String(value);
                option.label = `${count.toLocaleString()} datasets`;
                list.append(option);
            }
        }

        function add() {
            const row = template.content.firstElementChild.cloneNode(true);
            const select = row.querySelector(".comparison");
            for (const [value, label] of COMPARISONS) select.append(new Option(label, value));
            const list = row.querySelector("datalist");
            list.id = `builder-values-${lists++}`;
            const value = row.querySelector(".value");
            value.setAttribute("list", list.id);
            select.onchange = () => { value.hidden = WITHOUT_VALUE.includes(select.value); };
            row.querySelector(".field").onchange = () => suggest(row);
            row.querySelector(".remove").onclick = () => {
                row.remove();
                if (!rows.children.length) add();
            };
            rows.append(row);
            return row;
        }

        builder.querySelector("#builder-add").onclick = () => add().querySelector(".field").focus();
        builder.querySelector("#builder-write").onclick = () => {
            problem.hidden = true;
            const conditions = [];
            for (const [i, row] of [...rows.children].entries()) {
                const column = row.querySelector(".field").value;
                // A row left blank is not a condition.
                if (!column.trim() && !row.querySelector(".value").value.trim()) continue;
                try {
                    conditions.push(condition({
                        column,
                        comparison: row.querySelector(".comparison").value,
                        value: row.querySelector(".value").value,
                        kind: kinds.get(column.trim()) ?? "mixed",
                    }));
                } catch (error) {
                    problem.textContent = `Condition ${i + 1}: ${error.message}.`;
                    problem.hidden = false;
                    return;
                }
            }
            box.value = compose(conditions, builder.querySelector("#builder-any").value === "any");
            box.focus();
        };
        add();
    });
})();
