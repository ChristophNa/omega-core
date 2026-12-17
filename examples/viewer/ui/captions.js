// Captions: the document's @caption("text", startTime, endTime[, fade]) lines,
// shown centred at the bottom of the canvas while the animation clock is in
// each one's [startTime, endTime]. They follow the clock however it moves, so
// they play, pause and scrub with it.
//
// The compile response carries them as { text, startTime, endTime, fade }, the
// fade already resolved by the parser (0.5 s by default, at most half the
// interval). A zero field is omitted from that JSON, so each read defaults to 0.
//
// The text is set with textContent, never as markup: an exported page shows a
// document's captions to whoever opens it.

// opacityAt is how visible caption c is at time t: 0 outside its interval,
// ramping up over the fade after startTime and down over the fade before
// endTime, and 1 between.
export function opacityAt(c, t) {
    const start = c.startTime || 0;
    const end = c.endTime || 0;
    if (t < start || t > end) return 0;
    const fade = c.fade || 0;
    if (fade <= 0) return 1;
    return Math.min(1, (t - start) / fade, (end - t) / fade);
}

// drawCaptions draws the captions showing at time t on a canvas as the caption
// layer shows them (.caption-layer and .caption-line in style.css), for a video's
// frames. px is the canvas's pixels for one of the page's.
export function drawCaptions(ctx, captions, t, px) {
    const width = ctx.canvas.width / px;
    const size = Math.min(30, Math.max(14, window.innerWidth * 0.022));
    const lineHeight = size * 1.3;
    const [padX, padY, gap] = [14, 6, 6];
    ctx.save();
    ctx.scale(px, px);
    ctx.font = `${size}px 'Public Sans', sans-serif`;
    ctx.textAlign = "center";
    let bottom = ctx.canvas.height / px * 0.94;
    // From the bottom up: the last caption sits lowest.
    for (const c of [...captions].reverse()) {
        const opacity = opacityAt(c, t);
        if (opacity <= 0) continue;
        const text = c.text || "";
        const lines = wrapText(ctx, text, width * 0.8 - 2 * padX);
        // As in the page, text that had to wrap has a box of the full width allowed.
        const wrapped = lines.length > text.split("\n").length;
        const w = wrapped ? width * 0.8 : Math.max(...lines.map((l) => ctx.measureText(l).width)) + 2 * padX;
        const h = lines.length * lineHeight + 2 * padY;
        ctx.globalAlpha = opacity;
        ctx.fillStyle = "rgba(0, 0, 0, 0.6)";
        ctx.beginPath();
        ctx.roundRect((width - w) / 2, bottom - h, w, h, 8);
        ctx.fill();
        ctx.fillStyle = "#fff";
        const { fontBoundingBoxAscent: up, fontBoundingBoxDescent: down } = ctx.measureText("x");
        lines.forEach((line, i) => {
            ctx.fillText(line, width / 2, bottom - h + padY + i * lineHeight + (lineHeight - up - down) / 2 + up);
        });
        bottom -= h + gap;
    }
    ctx.restore();
}

// wrapText breaks text at its line ends, and at spaces where it is wider than max.
function wrapText(ctx, text, max) {
    return text.split("\n").flatMap((paragraph) => {
        const lines = [""];
        for (const word of paragraph.split(/[ \t]+/).filter(Boolean)) {
            const last = lines[lines.length - 1];
            const longer = last ? `${last} ${word}` : word;
            if (last && ctx.measureText(longer).width > max) lines.push(word);
            else lines[lines.length - 1] = longer;
        }
        return lines;
    });
}

// createCaptions adds the caption layer to container and returns setCaptions,
// which replaces the captions shown. getTime reads the animation clock.
export function createCaptions(container, getTime) {
    const layer = document.createElement("div");
    layer.className = "caption-layer";
    layer.setAttribute("aria-live", "polite");
    container.appendChild(layer);

    let captions = [];
    let lines = [];
    let running = false;

    function tick() {
        if (captions.length === 0) {
            running = false;
            return;
        }
        const t = getTime();
        for (let i = 0; i < captions.length; i++) {
            const a = opacityAt(captions[i], t);
            const line = lines[i];
            // A hidden caption leaves the stack, so the ones showing sit at the bottom.
            line.hidden = a <= 0;
            line.style.opacity = String(a);
        }
        requestAnimationFrame(tick);
    }

    return function setCaptions(list) {
        captions = Array.isArray(list) ? list : [];
        layer.replaceChildren();
        lines = captions.map((c) => {
            const line = document.createElement("div");
            line.className = "caption-line";
            line.textContent = c.text || "";
            line.hidden = true;
            layer.appendChild(line);
            return line;
        });
        if (captions.length > 0 && !running) {
            running = true;
            requestAnimationFrame(tick);
        }
    };
}
