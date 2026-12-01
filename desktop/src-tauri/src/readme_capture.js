(async () => {
  const originalPreferences = localStorage.getItem("precy-feed-preferences");
  const restorePreferences = () => {
    if (originalPreferences === null)
      localStorage.removeItem("precy-feed-preferences");
    else localStorage.setItem("precy-feed-preferences", originalPreferences);
  };
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const call = (command, arguments_ = {}) =>
    window.__TAURI_INTERNALS__.invoke("control", {
      command,
      arguments: arguments_,
    });
  let aliases = [];
  const normalize = (value) => {
    for (const [name, alias] of aliases) value = value.replaceAll(name, alias);
    return value
      .replace(/\/(?:home|Users)\/[^/\s]+/g, "/home/precy-user")
      .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, "192.0.2.20");
  };
  function sanitize() {
    const walker = document.createTreeWalker(
      document.body,
      NodeFilter.SHOW_TEXT,
    );
    for (let node; (node = walker.nextNode());) {
      const value = normalize(node.textContent);
      if (value !== node.textContent) node.textContent = value;
    }
    document.querySelectorAll("input").forEach((input) => {
      if (input.type !== "password") {
        input.value = normalize(input.value);
        input.placeholder = normalize(input.placeholder);
      }
    });
  }
  async function capture(name) {
    sanitize();
    await wait(50);
    await window.__TAURI_INTERNALS__.invoke("capture", { name });
  }
  try {
    for (let i = 0; i < 100; i++) {
      if (document.querySelector(".session-actions")) break;
      await wait(100);
    }
    await wait(2200);
    let state = await call("status");
    if (!state.running) await call("start", { role: "host" });
    for (let attempt = 0; attempt < 60; attempt++) {
      state = await call("status");
      if (state.running && state.connections?.some((peer) => peer.online))
        break;
      await wait(100);
    }
    const names = [
      ...new Set([
        ...(state.screens || []).map((peer) => peer.name),
        ...(state.discovered || []).map((peer) => peer.hostname),
      ]),
    ];
    aliases = names
      .filter(Boolean)
      .sort((a, b) => b.length - a.length)
      .flatMap((name, index) => [
        [name, index === 0 ? "Studio Mac" : `Remote computer ${index + 1}`],
        [
          name.replace(/\.$/, ""),
          index === 0 ? "Studio Mac" : `Remote computer ${index + 1}`,
        ],
      ]);
    const peer =
      state.connections
        ?.find((peer) => peer.online)
        ?.address?.replace(/:\d+$/, "") ||
      state.discovered?.[0]?.addresses?.[0];
    if (!peer)
      throw Error(
        "Connect a paired computer before capturing the video gallery",
      );
    for (const [page, name] of [
      ["Computers", "computers"],
      ["Displays", "displays"],
      ["Files", "files"],
      ["Settings", "settings"],
    ]) {
      [...document.querySelectorAll("nav button")]
        .find((button) => button.textContent === page)
        .click();
      await wait(500);
      window.scrollTo(0, 0);
      await capture(name);
    }
    [...document.querySelectorAll("nav button")]
      .find((button) => button.textContent === "Video feed")
      .click();
    await wait(400);
    await call("video_view", {
      host: peer,
      fps: 60,
      bitrate: 40000000,
      max_width: 1920,
      max_height: 1080,
    });
    for (let i = 0; i < 200; i++) {
      const canvas = document.querySelector(".video-canvas");
      if (Number(canvas?.dataset.presented) >= 3) break;
      await wait(100);
    }
    const canvas = document.querySelector(".video-canvas");
    if (!Number(canvas?.dataset.presented))
      throw Error("No real video frames available for documentation");
    [...document.querySelectorAll("button")]
      .find((button) => button.textContent === "Fullscreen")
      .click();
    const stats = document.querySelector(".feed-toolbar input[type=checkbox]");
    if (stats?.checked) stats.click();
    await wait(500);
    await capture("video-feed");
    restorePreferences();
    await window.__TAURI_INTERNALS__.invoke("ui_check_result", {
      passed: true,
      message:
        "Native documentation screenshots captured; publication identifiers normalized.",
    });
  } catch (error) {
    restorePreferences();
    await window.__TAURI_INTERNALS__.invoke("ui_check_result", {
      passed: false,
      message: String(error),
    });
  }
})();
