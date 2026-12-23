<p align="center"><img src="src-tauri/icons/128x128.png" width="96" alt="Lipi"></p>

<h1 align="center">Lipi</h1>

<p align="center"><b>Talk instead of typing.</b><br>Press a key, speak, and your words appear in the app you're using. Free, open source, and private: your voice stays on your own computers.</p>

<p align="center"><a href="https://github.com/craftpip/lipi/releases/latest">Download for Linux and Mac</a></p>

## What it does

- **Works in every app.** Hold a key and talk, or tap it to start and stop. Mouse buttons work as keys too, and Talk can have a second one.
- **No waiting.** Say the next thing while the last words are still being written. They arrive in the order you said them.
- **Sends for you.** An Enter shortcut finishes the words and presses Enter; hold it to talk and send in one go.
- **Stays out of the way.** A small pill can follow your mouse while you talk, and you can choose apps, such as games, where Lipi's shortcuts stay off. (On Mac and on KDE Plasma with Wayland.)
- **Your models.** Whisper, Parakeet and many others, for about 100 languages, on your graphics card when there is one.
- **Your words.** A dictionary for names and terms, and a history of everything you said.
- **One server for all your devices.** An always-on Lipi can transcribe for your phones and other computers, and your phone can type on your computer.
- **Tells you about new versions** and installs them with one click.

## Install

|                                      | Download                     | Then                                  |
| ------------------------------------ | ---------------------------- | ------------------------------------- |
| **Ubuntu 24.04, Debian 13** or newer | `Lipi_<version>_amd64.deb`   | `sudo apt install ./Lipi_*_amd64.deb` |
| **Mac** (Apple silicon)              | `Lipi_<version>_aarch64.dmg` | Drag Lipi to Applications             |

Both are on the [releases page](https://github.com/craftpip/lipi/releases/latest). There is no Windows release; the code still supports Windows, so you can [build it yourself](BUILD.md).

**On a Mac**, Apple hasn't checked this app, so the first time macOS refuses to open it. Allow it under **System Settings > Privacy & Security**. Then allow the microphone, and Accessibility, which Lipi needs for its shortcuts and to paste your words.

**On Linux**, Lipi needs a small tool to paste: `xdotool` on X11, `wtype` or `dotool` on Wayland. See [Linux](docs/TROUBLESHOOTING.md#linux).

## Start talking

1. Open Lipi. It helps you pick a model and downloads it.
2. Click into any text field.
3. Hold `Ctrl+Alt+Space` (`Option+Space` on a Mac), speak, and let go.

Change the keys under **Settings > Shortcuts**.

## Use one computer for all your devices

1. On the computer that is always on, open **Settings > Devices**, turn on **Run the server**, and add a device to get its key.
2. On your other computers, enter that computer's address and the key under **Connect this computer to your server**. To have it transcribe for them, choose the server under **Settings > Models**; to let your phone type there, turn on **Let devices type here**.
3. On your phone, enter the same in the Lipi phone app. It isn't published yet.

Each device gets its own key; remove a key to cut that device off. A server without a screen runs with `lipi --server --start-hidden --no-tray`. Traffic is plain HTTP, so keep it to your home network or a VPN, and don't open the port to the internet.

Requests use the OpenAI transcription format (`POST /v1/audio/transcriptions`), so other programs can use the server too.

## Privacy

Your voice is turned into text on your computer, or on your own server if you set one up. Lipi goes online to download models and to look for updates, which you can turn off under **Settings > About**. If you turn on Post Process with an online AI service, your text goes to the service you chose.

## Commands

```bash
lipi --toggle-transcription    # start or stop talking
lipi --toggle-post-process     # the same, with post-processing
lipi --cancel                  # drop what you're saying
lipi --start-hidden            # start without a window
lipi --help                    # everything else
```

On a Mac, the program is `/Applications/Lipi.app/Contents/MacOS/lipi`.

## More

- [Troubleshooting](docs/TROUBLESHOOTING.md): Linux and Wayland, Mac permissions, adding models by hand, changing text with your own script
- [Build from source](BUILD.md)
- [Contributing](CONTRIBUTING.md) and [translating](CONTRIBUTING_TRANSLATIONS.md)

## Thanks

Lipi is a fork of **[Handy](https://github.com/cjpais/Handy)** by CJ Pais and its contributors, who built most of what is here. Lipi is a separate project: Handy's makers don't endorse or support it, so please report problems with Lipi [here](https://github.com/craftpip/lipi/issues), not to them.

The Lipi phone app is a fork of [ThumbFree](https://github.com/kabrapratik28/ThumbFree) by Pratik Kabra (Apache 2.0). The sounds named "ThumbFree" (`src-tauri/resources/tick_*.wav`) come from it.

Also [Whisper](https://github.com/openai/whisper), [ggml](https://github.com/ggml-org/ggml), [Silero VAD](https://github.com/snakers4/silero-vad) and [Tauri](https://tauri.app).

## License

[MIT](LICENSE). What Lipi contains from others is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
