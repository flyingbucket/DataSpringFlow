// vis-network owns the layout and hit testing. Draw labels in CSS pixels so
// fitting a large registry never shrinks the text below a readable size.
export function drawOverlay(ctx, network, points, colors, activeId, density) {
    const scale = network.getScale();
    const ratio = ctx.getTransform().a / scale;
    const width = ctx.canvas.clientWidth, height = ctx.canvas.clientHeight;
    const positions = network.getPositions();
    const visible = new Map();
    for (const point of points) {
        const { x, y } = network.canvasToDOM(positions[point.id]);
        const r = point.size * scale;
        if (x + r >= 0 && x - r <= width && y + r >= 0 && y - r <= height) {
            visible.set(point.id, { ...point, x, y, r });
        }
    }
    ctx.save();
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    const active = visible.get(activeId);
    let labels = [...visible.values()];
    // Thin edges become subpixel lines in large graphs. Add just enough
    // contrast to keep the connections visible at overview scale.
    if (!active && scale < .5) {
        ctx.beginPath();
        for (const point of labels) {
            for (const id of point.upstream) {
                const parent = visible.get(id);
                if (!parent) continue;
                ctx.moveTo(parent.x, parent.y);
                ctx.lineTo(point.x, point.y);
            }
        }
        ctx.strokeStyle = colors.line;
        ctx.lineWidth = .85;
        ctx.globalAlpha = .5 - scale;
        ctx.stroke();
        ctx.globalAlpha = 1;
    }
    if (active) {
        ctx.fillStyle = colors.bg;
        ctx.globalAlpha = .8;
        ctx.fillRect(0, 0, width, height);
        ctx.globalAlpha = 1;
        labels = [active];
        for (const id of active.links) {
            const other = visible.get(id);
            if (!other) continue;
            labels.push(other);
            if (active.upstream.includes(id)) arrow(ctx, other, active, colors.healthy);
            else arrow(ctx, active, other, colors.healthy);
        }
        for (const point of labels) {
            ctx.beginPath();
            ctx.arc(point.x, point.y, point.r, 0, 2 * Math.PI);
            ctx.fillStyle = colors[point.kind];
            ctx.fill();
        }
        ctx.beginPath();
        ctx.arc(active.x, active.y, active.r + 5, 0, 2 * Math.PI);
        ctx.strokeStyle = colors.healthy;
        ctx.lineWidth = 1.5;
        ctx.stroke();
    }

    // Reserve room for the tools, dots, then high-degree labels first.
    const occupied = [
        [0, 0, 275, 62], [width - 62, 0, width, 62],
        [0, height - 60, 260, height], [width - 145, height - 60, width, height],
    ];
    for (const { x, y, r } of visible.values()) occupied.push([x - r - 3, y - r - 3, x + r + 3, y + r + 3]);
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.lineWidth = 4;
    ctx.lineJoin = "round";
    ctx.strokeStyle = colors.bg;
    const capacity = Math.min(labels.length, width * height / 18000);
    let budget = Math.ceil(capacity * density / 75);
    for (const point of labels) {
        const primary = point === active;
        const opacity = active ? 1 : Math.min(1, scale * 3 + density / 65 + Math.min(4, point.links.length) * .18 - 1.4);
        if (!active && (budget <= 0 || opacity < .45)) break;
        ctx.font = primary ? "600 14px Arial, sans-serif" : "13px Arial, sans-serif";
        const text = shorten(ctx, primary || scale > 1.2 ? point.name ?? point.id : point.label, Math.min(width * .8, 280));
        const half = ctx.measureText(text).width / 2;
        const position = placeLabel(point, half, occupied, width, height, visible, primary);
        if (!position) continue;
        const [x, y] = position;
        ctx.globalAlpha = opacity;
        ctx.fillStyle = primary ? colors.healthy : active ? colors.text : colors.muted;
        ctx.strokeText(text, x, y);
        ctx.fillText(text, x, y);
        occupied.push([x - half - 5, y - 10, x + half + 5, y + 10]);
        budget--;
    }
    ctx.restore();
}

function shorten(ctx, text, limit) {
    if (ctx.measureText(text).width <= limit) return text;
    const chars = Array.from(text);
    let low = 0, high = chars.length;
    while (low + 1 < high) {
        const mid = Math.floor((low + high) / 2);
        if (ctx.measureText(chars.slice(0, mid).join("") + "…").width <= limit) low = mid;
        else high = mid;
    }
    return chars.slice(0, low).join("") + "…";
}

function placeLabel(point, half, occupied, width, height, visible, primary) {
    const { x, y, r } = point;
    const gap = r + (primary ? 19 : 15);
    const side = r + half + 9;
    const candidates = [[x, y + gap], [x, y - gap], [x + side, y], [x - side, y]];
    let fallback;
    for (const [cx, cy] of candidates) {
        if (cx - half < 5 || cx + half > width - 5 || cy < 12 || cy > height - 12) continue;
        if (occupied.some(([l, t, r, b]) => cx + half > l && cx - half < r && cy + 9 > t && cy - 9 < b)) continue;
        fallback ??= [cx, cy];
        // Prefer the side facing away from the node's incident edges.
        if (point.links.every(id => {
            const other = visible.get(id);
            if (!other) return true;
            const dx = other.x - x, dy = other.y - y;
            return cx === x ? dy * (cy - y) <= 0 || Math.abs(dx * (gap - 9)) > Math.abs(dy * half)
                : dx * (cx - x) <= 0 || Math.abs(dy * (side - half)) > Math.abs(dx * 9);
        })) return [cx, cy];
    }
    if (fallback || !primary) return fallback;
    const clamped = Math.max(half + 5, Math.min(width - half - 5, x));
    return [clamped, y > height / 2 ? y - gap : y + gap];
}

function arrow(ctx, from, to, color) {
    const angle = Math.atan2(to.y - from.y, to.x - from.x);
    const end = Math.hypot(to.x - from.x, to.y - from.y) - to.r - 4;
    if (end <= from.r) return;
    ctx.save();
    ctx.translate(from.x, from.y);
    ctx.rotate(angle);
    ctx.strokeStyle = ctx.fillStyle = color;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.moveTo(from.r, 0);
    ctx.lineTo(end, 0);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(end, 0);
    ctx.lineTo(end - 8, -3.5);
    ctx.lineTo(end - 8, 3.5);
    ctx.fill();
    ctx.restore();
}
