# Fetlar

Read, write, compare and search Word, Excel and PowerPoint files, exactly as their authors see them. Real list
numbers, Excel number formats, merged cells, highlights and comments; writes docx, xlsx and CSV; fills templates;
compares two versions; searches indexed folders, with Arabic and right-to-left text. One offline program for macOS,
Windows and Linux. Your files never leave your computer. Free and open source (Apache-2.0).

```sh
npx -y fetlar report.docx          # read a file as Markdown
npm install -g fetlar               # or install the `fetlar` command
```

## Use it with your AI

`fetlar mcp` is an MCP server with nine tools to read, write, fill, compare and search Office files.

```sh
claude mcp add --scope user fetlar -- npx -y fetlar mcp
```

Claude Desktop, Cursor and other clients:

```json
{ "mcpServers": { "fetlar": { "command": "npx", "args": ["-y", "fetlar", "mcp"] } } }
```

## Notes

- This package is a small launcher. npm installs one more package, `@fetlar/<system>-<processor>`, with the real
  program for your computer. Install with optional dependencies on (the default).
- Update with npm (`npm update -g fetlar`). Other ways to install, including Homebrew and a one-line script,
  are at https://fetlar.dev/download/.

Docs: https://fetlar.dev/docs/ · Source: https://github.com/iamsj7/fetlar
