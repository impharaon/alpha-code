// Shows the one file this page was opened for: a drawing as it is, a sound or a film with the bar of the
// released client (`design-system/rich/media.tsx`). The file is data that arrives by its own address; what is
// in it never runs.
"use strict";
(() => {
  const figure = document.querySelector("figure");
  const words = navigator.language.startsWith("zh")
    ? { play: "播放", pause: "暂停", place: "播放进度" }
    : { play: "Play", pause: "Pause", place: "Position" };

  const time = (seconds) => {
    const all = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
    const two = (value) => String(value).padStart(2, "0");
    const [hours, minutes] = [Math.floor(all / 3600), Math.floor((all % 3600) / 60)];
    return hours > 0 ? `${hours}:${two(minutes)}:${two(all % 60)}` : `${minutes}:${two(all % 60)}`;
  };

  const controls = (media) => {
    const bar = document.querySelector("#player").content.cloneNode(true).querySelector(".bar");
    const part = (name) => bar.querySelector(name);
    const [button, track, played, thumb] = ["button", ".track", ".track i", ".track b"].map(part);
    const length = () => (Number.isFinite(media.duration) ? media.duration : 0);
    // Some do not say how long they are.
    const go = (seconds) => {
      media.currentTime = Math.min(Math.max(0, seconds), length() || Infinity);
    };
    // The application calls this for a time an answer names. At its end a recording would begin anew.
    globalThis.__codepuppyPlayFrom = (seconds) => {
      go(seconds);
      if (seconds < (length() || Infinity)) void media.play();
    };
    const draw = () => {
      const share = length() > 0 ? Math.min(media.currentTime / length(), 1) * 100 : 0;
      played.style.width = thumb.style.left = `${share}%`;
      part(".now").textContent = time(media.currentTime);
      part(".end").textContent = time(length());
      bar.classList.toggle("playing", !media.paused);
      button.setAttribute("aria-label", media.paused ? words.play : words.pause);
      track.setAttribute("aria-valuemax", String(Math.round(length())));
      track.setAttribute("aria-valuenow", String(Math.round(media.currentTime)));
      track.setAttribute("aria-valuetext", `${time(media.currentTime)} / ${time(length())}`);
    };
    for (const news of ["timeupdate", "seeked", "durationchange", "play", "pause", "ended"]) {
      media.addEventListener(news, draw);
    }
    button.addEventListener("click", () => void (media.paused ? media.play() : media.pause()));
    const drag = (event) => {
      const place = track.getBoundingClientRect();
      if (place.width > 0) go(((event.clientX - place.left) / place.width) * length());
    };
    track.addEventListener("pointerdown", (event) => {
      track.setPointerCapture(event.pointerId);
      drag(event);
    });
    track.addEventListener("pointermove", (event) => {
      if (track.hasPointerCapture(event.pointerId)) drag(event);
    });
    track.addEventListener("keydown", (event) => {
      const step = event.shiftKey ? 15 : 5;
      const places = {
        ArrowRight: media.currentTime + step,
        ArrowLeft: media.currentTime - step,
        Home: 0,
        End: length(),
      };
      if (!(event.key in places)) return;
      go(places[event.key]);
      event.preventDefault();
    });
    track.setAttribute("aria-label", words.place);
    draw();
    return bar;
  };

  const shown = async () => {
    const answer = await fetch("document");
    if (!answer.ok) return "failed";
    const file = await answer.blob();
    const family = file.type.split("/")[0];
    figure.className = family;
    if (family === "image") {
      const picture = new Image();
      picture.src = URL.createObjectURL(file);
      figure.append(picture);
      await picture.decode();
      return "rendered";
    }
    const media = document.createElement(family === "video" ? "video" : "audio");
    media.preload = "auto";
    media.src = URL.createObjectURL(file);
    figure.append(media);
    // A film is shown once its first picture is there.
    await new Promise((ready, wrong) => {
      media.addEventListener("loadeddata", ready, { once: true });
      media.addEventListener("error", () => wrong(media.error), { once: true });
    });
    figure.append(controls(media));
    return "rendered";
  };

  // What the application asks of every page that lays out a document of its own.
  globalThis.__codepuppyOfficeSettled = shown().then(
    (status) => ({ status }),
    () => ({ status: "failed" }),
  );
})();
