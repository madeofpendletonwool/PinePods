// Applies the last theme before anything is drawn, so no other theme flashes while the app loads.
// The colours are stored by components/theme.rs, one set for each system mode.
(function () {
    try {
        const cache = JSON.parse(localStorage.getItem("theme_cache"));
        if (!cache) return;
        const dark = matchMedia("(prefers-color-scheme: dark)").matches;
        const look = !cache.settings.match_system ? cache.fixed : dark ? cache.dark : cache.light;
        const style = document.documentElement.style;
        for (const [name, value] of Object.entries(look.vars)) style.setProperty(name, value);
        const meta = document.querySelector('meta[name="theme-color"]');
        if (meta) meta.content = look.vars["--background-color"];
    } catch (e) {}
})();
