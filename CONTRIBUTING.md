# Contributing to Lipi

Bug reports, fixes and translations are welcome.

## Report a problem

[Open an issue](https://github.com/craftpip/lipi/issues/new/choose) with:

- your Lipi version (**About** in the app) and operating system
- what you did, what happened, and what you expected
- the log, if you have it. Take out anything private you dictated.

Look at [Troubleshooting](docs/TROUBLESHOOTING.md) first.

## Change the code

1. Set up your computer with [BUILD.md](BUILD.md). [AGENTS.md](AGENTS.md) explains how the code is organized, for people as well as for AI tools.
2. Keep the change to one thing. For a new feature, open an issue first so we can agree on it.
3. All text in the app goes through translations; see [AGENTS.md](AGENTS.md#internationalization-i18n).
4. Before you open the pull request, run:

   ```bash
   bun run lint
   bun run format:check
   cd src-tauri && cargo clippy && cargo test
   ```

5. Use conventional commit messages (`feat:`, `fix:`, `docs:`) that say why.

A problem that is also in [Handy](https://github.com/cjpais/Handy), which Lipi is a fork of, is best fixed there; Handy has its own rules for contributing.

## Translate

See [CONTRIBUTING_TRANSLATIONS.md](CONTRIBUTING_TRANSLATIONS.md).

## License

Your contributions are licensed under the [MIT License](LICENSE).
