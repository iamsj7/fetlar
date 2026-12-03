# npm packages

`npx -y fetlar mcp` and `npm install -g fetlar` come from these packages:

- `fetlar`: a small Node launcher (`fetlar/bin/fetlar.js`) with one optional dependency per system;
- `@fetlar/darwin-arm64`, `darwin-x64`, `linux-arm64`, `linux-x64`, `win32-arm64`, `win32-x64`: the program
  itself, taken from the signed release archives on fetlar.dev. npm installs only the one that matches the computer,
  so no install script runs and nothing is downloaded at run time.

To release, after the archives are uploaded to fetlar.dev:

```sh
npm/build.sh X.Y.Z                       # verifies the signed SHA256SUMS, builds target/npm/X.Y.Z
cd target/npm/X.Y.Z
for d in darwin-arm64 darwin-x64 linux-arm64 linux-x64 win32-arm64 win32-x64; do (cd $d && npm publish); done
cd fetlar && npm publish                 # last: it depends on the six above
```

`mcpName` in `fetlar`'s package.json (`io.github.iamsj7/fetlar`) is what the official MCP Registry checks when
the server is published there.
