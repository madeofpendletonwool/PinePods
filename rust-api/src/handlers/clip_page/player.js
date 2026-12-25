// The player on a shared clip's page. Without it the browser's own controls are used.
(() => {
  const audio = document.querySelector("audio");
  const player = document.querySelector(".player");
  if (!audio || !player) return;
  const button = player.querySelector("button");
  const track = player.querySelector(".track");
  const done = track.querySelector(".done");
  const [now, total] = document.querySelectorAll(".times span");
  const error = document.querySelector(".error");
  const known = Number(player.dataset.seconds);

  const length = () => (Number.isFinite(audio.duration) && audio.duration > 0 ? audio.duration : known);
  const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
  const show = () => {
    const part = Math.min(audio.currentTime / length(), 1);
    done.style.clipPath = `inset(0 ${100 - part * 100}% 0 0)`;
    now.textContent = clock(audio.currentTime);
    total.textContent = clock(length());
    track.setAttribute("aria-valuenow", Math.round(audio.currentTime));
    track.setAttribute("aria-valuetext", clock(audio.currentTime));
  };
  let frame = 0;
  const run = () => {
    show();
    frame = audio.paused ? 0 : requestAnimationFrame(run);
  };
  const seek = (to) => {
    audio.currentTime = Math.max(0, Math.min(to, length()));
    show();
  };

  audio.controls = false;
  audio.hidden = true;
  player.hidden = false;
  document.querySelector(".times").hidden = false;

  button.addEventListener("click", () => {
    if (!audio.paused) return audio.pause();
    error.hidden = true;
    if (audio.error) audio.load();
    if (audio.readyState < 3) player.classList.add("waiting");
    audio.play().catch(() => {});
  });
  audio.addEventListener("play", () => player.classList.add("playing"));
  audio.addEventListener("pause", () => player.classList.remove("playing", "waiting"));
  audio.addEventListener("waiting", () => player.classList.add("waiting"));
  audio.addEventListener("playing", () => {
    player.classList.remove("waiting");
    if (!frame) run();
  });
  audio.addEventListener("ended", () => { audio.currentTime = 0; show(); });
  audio.addEventListener("loadedmetadata", show);
  audio.addEventListener("error", () => {
    player.classList.remove("playing", "waiting");
    error.hidden = false;
  });

  const at = (e) => {
    const box = track.getBoundingClientRect();
    seek(((e.clientX - box.left) / box.width) * length());
  };
  track.addEventListener("pointerdown", (e) => { track.setPointerCapture(e.pointerId); at(e); });
  track.addEventListener("pointermove", (e) => { if (track.hasPointerCapture(e.pointerId)) at(e); });
  track.addEventListener("keydown", (e) => {
    const step = { ArrowLeft: -5, ArrowRight: 5 }[e.key];
    if (step) { e.preventDefault(); seek(audio.currentTime + step); }
  });
  show();
})();
