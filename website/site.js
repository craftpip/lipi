// Two jobs. First, the download buttons: point them at the newest release's
// files and show the keys for the visitor's computer. Second, the scenes:
// each plays a short loop of Lipi at work while it is on screen. Nothing here
// listens to a microphone; the scenes are drawn.
(function () {
  var $ = function (selector, root) {
    return (root || document).querySelector(selector);
  };
  var still = matchMedia("(prefers-reduced-motion: reduce)").matches;

  /* Downloads and keys */

  var platform =
    (navigator.userAgentData && navigator.userAgentData.platform) ||
    navigator.platform ||
    "";
  var phone = /Android|iPhone|iPad/i.test(navigator.userAgent || "");
  var mac = !phone && /Mac/i.test(platform);
  var linux = !phone && /Linux/i.test(platform);
  var download = $("#download");
  var note = $("#download-note");

  if (mac) {
    document.querySelectorAll("[data-talk]").forEach(function (keys) {
      keys.innerHTML = '<kbd>Option</kbd><kbd class="wide">Space</kbd>';
    });
    download.textContent = "Download for Mac";
    note.textContent = "Free, for Apple silicon. Also for Linux. No account.";
  } else if (linux) {
    download.textContent = "Download for Linux";
    note.textContent = "Free, for Ubuntu and Debian. Also for Mac. No account.";
  } else {
    // Windows, phones and anything else: show every download.
    download.href = "#install";
  }

  fetch("https://api.github.com/repos/craftpip/lipi/releases/latest")
    .then(function (response) {
      return response.ok ? response.json() : Promise.reject();
    })
    .then(function (release) {
      var files = {};
      (release.assets || []).forEach(function (asset) {
        if (/_amd64\.deb$/.test(asset.name))
          files.deb = asset.browser_download_url;
        if (/_aarch64\.dmg$/.test(asset.name))
          files.dmg = asset.browser_download_url;
      });
      if (files.deb) $("#deb").href = files.deb;
      if (files.dmg) $("#dmg").href = files.dmg;
      if (mac && files.dmg) download.href = files.dmg;
      if (linux && files.deb) download.href = files.deb;
      if (release.tag_name) {
        $("#version").textContent =
          "The newest version is " + release.tag_name.replace(/^v/, "") + ".";
      }
    })
    .catch(function () {});

  /* Helpers for the scenes */

  function wait(ms) {
    return new Promise(function (resolve) {
      setTimeout(resolve, ms);
    });
  }

  // Resolves while the element is on screen, so a scene out of view rests.
  function watcher(element) {
    var visible = false;
    var waiting = [];
    new IntersectionObserver(
      function (entries) {
        visible = entries[0].isIntersecting;
        if (visible) waiting.splice(0).forEach((resolve) => resolve());
      },
      { threshold: 0.2 },
    ).observe(element);
    return function () {
      return visible
        ? Promise.resolve()
        : new Promise((resolve) => waiting.push(resolve));
    };
  }

  // Words arrive a few at a time, as Lipi writes them.
  async function write(out, text, ms, alive) {
    var words = text.split(" ");
    for (var i = 0; i < words.length; i++) {
      if (alive && !alive()) return;
      out.textContent += (out.textContent ? " " : "") + words[i];
      await wait(ms);
    }
  }

  function message(list, who, text) {
    var bubble = document.createElement("div");
    bubble.className = "msg " + who;
    bubble.textContent = text;
    list.appendChild(bubble);
    while (list.children.length > 4) list.firstChild.remove();
  }

  // The pill: listening, then "Transcribing..." for a moment, then gone.
  function pillOn(pill) {
    pill.turn = (pill.turn || 0) + 1;
    pill.classList.remove("writing");
    pill.classList.add("on");
  }
  async function pillOff(pill) {
    var mine = (pill.turn = (pill.turn || 0) + 1);
    pill.classList.add("writing");
    await wait(620);
    if (pill.turn !== mine) return;
    pill.classList.remove("on");
    await wait(220);
    if (pill.turn === mine) pill.classList.remove("writing");
  }

  function play(element, loop) {
    var seen = watcher(element);
    (async function () {
      for (;;) {
        await seen();
        await loop();
      }
    })();
  }

  /* Hero: the same keys in three apps, and the visitor can hold them */

  (function () {
    var stage = $("#s-hero");
    var title = $(".win-title", stage);
    var out = $(".out", stage);
    var pill = $(".pill", stage);
    var keys = $(".keyrow", stage);
    var apps = [
      ["Mail to Asha", "Hi Asha, the report is ready. I'll send it tonight."],
      ["Chat", "Running ten minutes late, save me a seat."],
      ["Ask your AI", "Refactor the login page and add tests for it."],
      ["Notes", "Buy rice, lentils and two lemons on the way home."],
    ];
    var at = 0;
    var turn = 0; // goes up when the visitor takes over, to stop older writing
    var manual = false;
    var held = false;

    function open(app) {
      title.textContent = app[0];
      $(".win-body", stage).dataset.context = [
        "Subject    Friday’s report",
        "Asha    Are you close?",
        "New conversation",
        "Shopping list",
      ][at];
      out.textContent = "";
    }
    function listen(on) {
      keys.classList.toggle("down", on);
      if (on) pillOn(pill);
      else pillOff(pill);
    }

    function press(event) {
      if (
        event.type === "keydown" &&
        event.key !== " " &&
        event.key !== "Enter"
      )
        return;
      event.preventDefault();
      if (held) return;
      held = true;
      manual = true;
      turn++;
      at = (at + 1) % apps.length;
      open(apps[at]);
      listen(true);
    }
    function release() {
      if (!held) return;
      held = false;
      listen(false);
      var mine = ++turn;
      write(out, apps[at][1], still ? 0 : 60, function () {
        return mine === turn;
      });
    }
    keys.addEventListener("pointerdown", press);
    keys.addEventListener("keydown", press);
    keys.addEventListener("keyup", release);
    keys.addEventListener("blur", release);
    keys.addEventListener("contextmenu", (event) => event.preventDefault());
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);

    open(apps[0]);
    if (still) {
      out.textContent = apps[0][1];
      return;
    }
    var seen = watcher(stage);
    (async function () {
      while (!manual) {
        await seen();
        var mine = turn;
        var alive = () => mine === turn && !manual;
        open(apps[at]);
        await wait(700);
        if (!alive()) return;
        listen(true);
        await wait(1900);
        if (!alive()) return;
        listen(false);
        await wait(620);
        await write(out, apps[at][1], 70, alive);
        await wait(2200);
        if (!alive()) return;
        at = (at + 1) % apps.length;
      }
    })();
  })();

  /* Talk and send: the Enter key in a chat */

  (function () {
    var stage = $("#s-send");
    var list = $(".msgs", stage);
    var out = $(".out", stage);
    var pill = $(".pill", stage);
    var keys = $(".keyrow", stage);
    var talk = [
      ["Are we still on for dinner?", "Yes, I booked a table for seven."],
      ["Perfect. Should I bring anything?", "Just yourself. See you there."],
    ];
    if (still) {
      message(list, "them", talk[0][0]);
      message(list, "me", talk[0][1]);
      return;
    }
    play(stage, async function () {
      list.textContent = "";
      for (var i = 0; i < talk.length; i++) {
        await wait(600);
        message(list, "them", talk[i][0]);
        await wait(900);
        keys.classList.add("down");
        pillOn(pill);
        await wait(1700);
        keys.classList.remove("down");
        pillOff(pill);
        await wait(620);
        await write(out, talk[i][1], 45);
        await wait(260);
        out.textContent = "";
        message(list, "me", talk[i][1]);
        await wait(700);
      }
      await wait(2200);
    });
  })();

  /* Never wait: three takes, said one after another, written in order */

  (function () {
    var stage = $("#s-queue");
    var out = $(".out", stage);
    var pill = $(".pill", stage);
    var keys = $(".keyrow", stage);
    var lane = $(".lane", stage);
    var said = [
      "Book the train for Friday morning.",
      "Ask Ravi if the hall is free on the tenth.",
      "And remind me to call the bank before five.",
    ];

    function take(number) {
      var chip = document.createElement("span");
      chip.className = "take";
      chip.textContent = "Writing " + number;
      lane.appendChild(chip);
      return chip;
    }
    if (still) {
      out.textContent = said.join(" ");
      said.forEach(function (_, i) {
        var chip = take(i + 1);
        chip.classList.add("done");
        chip.textContent = "Written " + (i + 1);
      });
      return;
    }
    play(stage, async function () {
      out.textContent = "";
      lane.textContent = "";
      var writing = Promise.resolve();
      for (let i = 0; i < said.length; i++) {
        keys.classList.add("down");
        pillOn(pill);
        await wait(1250);
        keys.classList.remove("down");
        pillOff(pill);
        let chip = take(i + 1);
        writing = writing.then(async function () {
          await wait(1300);
          await write(out, said[i], 55);
          chip.classList.add("done");
          chip.textContent = "Written " + (i + 1);
        });
        await wait(380);
      }
      await writing;
      await wait(2600);
    });
  })();

  /* The phone: hold the bubble, open its buttons, send with a volume key */

  (function () {
    var stage = $("#s-phone");
    var screen = $(".pscreen", stage);
    var list = $(".msgs", stage);
    var out = $(".out", stage);
    var orb = $(".orb", stage);
    var touch = $(".touch", stage);
    var enter = $(".b-enter", stage);
    var down = $(".vol.down", stage);
    var cap = $(".cap", stage);

    if (still) {
      message(list, "them", "Where are you?");
      message(list, "me", "On my way, ten minutes.");
      screen.classList.add("mega");
      cap.textContent = "Double tap the bubble for its buttons";
      return;
    }
    // After listening the ring turns while the words are worked out.
    async function worked() {
      orb.classList.remove("rec");
      orb.classList.add("work");
      await wait(600);
      orb.classList.remove("work");
    }
    async function tap(where, ms) {
      touch.classList.toggle("at-enter", where === "enter");
      touch.classList.add("on");
      await wait(ms);
      touch.classList.remove("on");
    }
    play(stage, async function () {
      list.textContent = "";
      out.textContent = "";
      screen.classList.remove("mega");
      message(list, "them", "Where are you?");

      cap.textContent = "Hold the bubble and talk";
      await wait(900);
      touch.classList.remove("at-enter");
      touch.classList.add("on");
      orb.classList.add("pressed");
      orb.classList.add("rec");
      await wait(1800);
      touch.classList.remove("on");
      orb.classList.remove("pressed");
      await worked();
      await write(out, "On my way, ten minutes.", 55);
      await wait(1100);

      cap.textContent = "Double tap it for its buttons";
      await tap("orb", 130);
      await wait(120);
      await tap("orb", 130);
      screen.classList.add("mega");
      await wait(1300);

      cap.textContent = "Enter sends it";
      enter.classList.add("hit");
      await tap("enter", 260);
      message(list, "me", out.textContent);
      out.textContent = "";
      await wait(300);
      enter.classList.remove("hit");
      await wait(700);
      message(list, "them", "Great. Bring the keys?");
      await wait(1100);

      cap.textContent = "Or hold volume down: talk and send without looking";
      down.classList.add("lit");
      orb.classList.add("rec");
      await wait(1900);
      down.classList.remove("lit");
      await worked();
      await write(out, "Got them.", 55);
      await wait(200);
      message(list, "me", out.textContent);
      out.textContent = "";
      await wait(2600);
    });
  })();

  /* Phone to computer */

  (function () {
    var stage = $("#s-cross");
    var orb = $(".orb", stage);
    var beam = $(".beam", stage);
    var out = $(".out", stage);
    var lines = [
      "Move the meeting to three and tell the team.",
      "Search for flights to Goa in March.",
    ];
    var at = 0;
    if (still) {
      out.textContent = lines[0];
      return;
    }
    play(stage, async function () {
      out.textContent = "";
      await wait(700);
      orb.classList.add("rec");
      beam.classList.add("on");
      await wait(1900);
      orb.classList.remove("rec");
      orb.classList.add("work");
      await wait(500);
      orb.classList.remove("work");
      beam.classList.remove("on");
      await write(out, lines[at], 60);
      at = (at + 1) % lines.length;
      await wait(2600);
    });
  })();

  /* The server: voice goes in, words come back, and a backup when it's off */

  (function () {
    var net = $("#s-net");
    var hub = $(".hub", net);
    var label = $("small", hub);
    var phoneState = $('[data-dev="phone"] .state', net);
    var laptopState = $('[data-dev="laptop"] .state', net);
    var a = $(".wire.a", net);
    var b = $(".wire.b", net);

    function fire(wire, way) {
      wire.classList.remove("in", "out");
      void wire.offsetWidth;
      wire.classList.add(way);
    }
    function at(state, where) {
      state.parentNode.querySelectorAll(".pick i").forEach(function (chip) {
        chip.classList.toggle("on", chip.dataset.at === where);
      });
    }
    async function job(state, wire, words) {
      at(state, "server");
      state.textContent = "Sends your voice";
      fire(wire, "in");
      await wait(820);
      hub.classList.add("busy");
      label.textContent = "Turning it into words";
      await wait(1000);
      hub.classList.remove("busy");
      label.textContent = "Runs the model";
      fire(wire, "out");
      await wait(820);
      state.textContent = words;
    }
    if (still) {
      at(phoneState, "server");
      at(laptopState, "self");
      phoneState.textContent = "Sends your voice, gets words back";
      laptopState.textContent = "Does the job itself when the server is off";
      return;
    }
    play(net, async function () {
      phoneState.textContent = "";
      laptopState.textContent = "";
      at(phoneState, "server");
      at(laptopState, "server");
      await wait(600);
      await job(phoneState, a, "“Running late, save me a seat.”");
      await wait(900);
      await job(laptopState, b, "“Send me the notes from this morning.”");
      await wait(1600);

      hub.classList.add("off");
      label.textContent = "Asleep";
      at(phoneState, "self");
      at(laptopState, "self");
      laptopState.textContent = "Server is off. Doing it itself.";
      await wait(1900);
      laptopState.textContent = "“Still works.”";
      await wait(2000);
      hub.classList.remove("off");
      label.textContent = "Runs the model";
      await wait(900);
    });
  })();

  const home = $(".home"),
    draft = $("#note"),
    log = $(".log");
  const overlay = $("#s-hero .pill").cloneNode(true);
  overlay.className = "pill";
  home.append(overlay);
  const first = log.firstElementChild.cloneNode(true);
  first.firstChild.nodeValue = "Bring the sketches to lunch.";
  first.lastElementChild.textContent = "June 12, 2026 at 09:09 AM";
  function finishNote() {
    draft.textContent = first.firstChild.nodeValue;
    log.prepend(first);
  }
  if (still) finishNote();
  else
    play(home, async () => {
      first.remove();
      draft.textContent = "";
      await wait(500);
      home.classList.add("held");
      pillOn(overlay);
      await wait(1700);
      home.classList.remove("held");
      await pillOff(overlay);
      finishNote();
      first.animate(
        [
          { transform: "translateY(-16px)", opacity: 0 },
          { transform: "none", opacity: 1 },
        ],
        260,
      );
      await wait(3400);
    });

  const gestures = [
    ["Hold", "Let go to type.", "See you at six."],
    ["Tap to talk", "Tap to start. Tap again to finish.", "Save me a seat."],
    ["Double tap", "Show or hide the buttons.", ""],
    ["Delete", "Remove one word per tap.", "Bring the maps"],
    ["Write", "Type so far and keep listening.", "Take the train."],
    ["Enter", "Send and keep listening.", "I’m on board."],
    ["Switch devices", "Choose where your words go.", "│"],
    [
      "Volume keys",
      "With buttons open, up talks. Hold down to talk and send.",
      "On my way.",
    ],
    ["Touchpad", "Move the pointer on your computer.", ""],
  ];
  gestures.forEach(([name, caption, result], index) => {
    const card = document.createElement("article");
    card.className = "clip";
    card.innerHTML =
      '<div class="picture" aria-hidden="true"><div class="sample"></div></div><h3>' +
      name +
      "</h3><p>" +
      caption +
      "</p>";
    $("#clips").append(card);
    const pic = $(".picture", card),
      sample = $(".sample", pic),
      bubble = $("#s-phone .bub").cloneNode(true);
    pic.append(bubble);
    const orb = $(".orb", pic),
      mark = $(".mi use", orb),
      touch = $(".touch", pic),
      buttons = pic.querySelectorAll(".capsule span");
    if (index === 6)
      pic.insertAdjacentHTML(
        "beforeend",
        '<span class="flash">Office PC</span>',
      );
    const flash = $(".flash", pic);
    if (index === 7)
      pic.insertAdjacentHTML(
        "beforeend",
        '<i class="vol up"></i><i class="vol down"></i>',
      );
    if (index === 8)
      sample.innerHTML =
        '<div class="pad"><i></i><span>Left</span><span>Air</span><span>Right</span></div><span class="cursor">➤</span>';
    function reset() {
      pic.classList.toggle("mega", index >= 3);
      pic.classList.remove("moving");
      if (flash) flash.classList.remove("on");
      sample.hidden = index === 2;
      sample.classList.remove("sent");
      if (index !== 8)
        sample.textContent = index === 3 ? "Bring the maps tomorrow" : "│";
      orb.className = "orb";
      mark.setAttribute("href", index === 8 ? "#m-desktop" : "#m-edit");
      buttons[0]
        .querySelector("use")
        .setAttribute("href", index === 8 ? "#m-desktop" : "#m-phone");
      buttons[2].classList.add("dim");
    }
    function listen() {
      orb.classList.add("rec");
      buttons[2].classList.remove("dim");
      if (index !== 0 && index !== 7) mark.setAttribute("href", "#stop");
    }
    function end() {
      if (index !== 8) sample.textContent = result;
      if (index === 2) pic.classList.add("mega");
      if (index === 4 || index === 5) listen();
      if (index === 5 || index === 7) sample.classList.add("sent");
      if (index === 6) {
        mark.setAttribute("href", "#m-desktop");
        buttons[0].querySelector("use").setAttribute("href", "#m-desktop");
        flash.classList.add("on");
      }
      if (index === 8) pic.classList.add("moving");
    }
    async function tap(y = 97, ms = 145) {
      touch.style.top = y + "px";
      touch.classList.add("on");
      await wait(ms);
      touch.classList.remove("on");
    }
    reset();
    if (still) {
      end();
      return;
    }
    play(card, async () => {
      reset();
      await wait(650 + (index % 3) * 280);
      if (index === 0) {
        listen();
        orb.classList.add("pressed");
        await tap(97, 1600);
      }
      if (index === 1) {
        await tap();
        listen();
        await wait(1700);
        await tap();
      }
      if (index === 2) {
        await tap();
        await wait(105);
        await tap();
      }
      if (index === 3) await tap(43);
      if (index === 4 || index === 5) {
        listen();
        await wait(1350);
        await tap(index === 4 ? 151 : 191);
      }
      if (index === 6) await tap(3);
      if (index === 7) {
        for (const key of pic.querySelectorAll(".vol")) {
          key.classList.add("lit");
          listen();
          await wait(1300);
          key.classList.remove("lit");
          orb.className = "orb work";
          await wait(500);
          orb.className = "orb";
          sample.textContent = "On my way.";
          await wait(480);
        }
      }
      if (index < 2) {
        orb.className = "orb work";
        mark.setAttribute("href", "#m-edit");
        await wait(550);
        orb.className = "orb";
      }
      end();
      await wait(2450);
    });
  });
})();
