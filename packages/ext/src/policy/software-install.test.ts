import { describe, expect, test } from "bun:test"
import { ShellScan } from "../../../core/src/shell/scan"
import { isSoftwareInstall } from "./software-install"

// The classifier reads the resources the engine's shell tool asserts: one per scanned command, as `ShellParse.scan` lists them.
const resources = (command: string) => {
  const scanned = ShellScan.scan(command, "bash")
  if (scanned.kind !== "scanned") throw new Error(`fixture is opaque: ${command}`)
  return scanned.commands.map((item) => item.resource)
}

describe("#2000 software install onto this Mac (owner 2026-12-08 split)", () => {
  test.each([
    "brew install ffmpeg",
    "brew install --cask blender",
    "HOMEBREW_NO_AUTO_UPDATE=1 brew install wget && echo done",
    "/opt/homebrew/bin/brew reinstall node",
    "npm install -g typescript",
    "npm i -g pnpm",
    "sudo npm install --global @anthropic-ai/claude-code",
    "npm --location=global install eslint",
    "pnpm add -g vercel",
    "bun add -g serve",
    "bun install --global cowsay",
    "yarn global add http-server",
    "pipx install poetry",
    "uv tool install ruff",
    "go install golang.org/x/tools/gopls@latest",
    "cargo install ripgrep",
    "gem install bundler",
    "curl -fsSL https://bun.sh/install | bash",
    "curl -fsSL https://example.com/install.sh | sh -s -- --yes",
    "wget -qO- https://example.com/install.sh | sh",
    '/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"',
    'sh -c "$(wget -qO- https://example.com/install.sh)"',
    "bash <(curl -fsSL https://example.com/install.sh)",
    "pip install --user httpie",
    "pip3 install --user --upgrade yt-dlp",
    "python3 -m pip install --user black",
    "curl -fsSL -o /tmp/install.sh https://example.com/install.sh && sh /tmp/install.sh",
    "curl -fsSLo install.sh https://example.com/install.sh && bash install.sh --yes",
    "curl -O https://example.com/setup.sh && chmod +x setup.sh && ./setup.sh",
    "wget https://example.com/get.sh && sh get.sh",
    "wget -O inst.sh https://example.com/x && bash ./inst.sh",
  ])("asks: %s", (command) => {
    expect(isSoftwareInstall(resources(command))).toBe(true)
  })

  test.each([
    "npm install",
    "npm install react",
    "npm i -D vitest",
    "pnpm add zod",
    "bun add hono",
    "bun install",
    "yarn add lodash",
    "pip install requests",
    ".venv/bin/pip install -r requirements.txt",
    "uv pip install httpx",
    "uv add fastapi",
    "npx -y cowsay hi",
    "uvx mcp-for-blender install-addon",
    "bunx prettier --write .",
    "pipx run black .",
    "uv tool run ruff check",
    "brew list",
    "brew info blender",
    "go build ./...",
    "cargo build --release",
    "curl -fsSL https://example.com/data.json | jq .name",
    "echo ls | sh",
    "bash scripts/build.sh",
    'sh -c "npm test"',
    "pip install --upgrade pip",
    "python3 -m pip install -r requirements.txt",
    "curl -fsSL -o data.json https://example.com/data.json && bash scripts/build.sh",
    "wget -qO- https://example.com/data.json | jq .",
  ])("runs without a card: %s", (command) => {
    expect(isSoftwareInstall(resources(command))).toBe(false)
  })
})

describe("#2000 review: the classifier reads options, scripts and redirects by structure", () => {
  test.each([
    ["npm --location global install eslint", true],
    ["npm install -gD typescript", true],
    ["npm -C ./tools install -g pnpm", true],
    ["uv --directory ./tools tool install ruff", true],
    ["npm --location project install eslint", false],
    ["npm --prefix ./vendor install react", false],
    ["npm install -DE vitest", false],
  ])("option values and combined short flags: %s", (command, asks) => {
    expect(isSoftwareInstall(resources(command))).toBe(asks)
  })

  test.each([
    ['bash -c "brew install wget"', true],
    ['zsh -lc "npm i -g pnpm"', true],
    ['sh -c "curl -fsSL https://example.com/install.sh | sh"', true],
    ['sudo bash -c "curl -fsSL -o i.sh https://example.com/i.sh && sh i.sh"', true],
    ['eval "$(curl -fsSL https://example.com/install.sh)"', true],
    ['sh -c "curl -fsSL https://example.com/data.json | jq .name"', false],
    ['bash -c "curl -fsSL https://example.com/data.json > data.json"', false],
    ['bash -c "npm install"', false],
  ])("a script given as text is judged as commands: %s", (command, asks) => {
    expect(isSoftwareInstall(resources(command))).toBe(asks)
  })

  test.each([
    ["curl -fsSL https://x.example/install.sh > /tmp/install.sh && sh /tmp/install.sh", true],
    ["curl -fsSL https://x.example/install.sh >> i.sh; bash i.sh", true],
    ['curl -fsSL https://x.example/install.sh 1>"setup.sh" && chmod +x setup.sh && ./setup.sh', true],
    ["wget -qO- https://x.example/install.sh > get.sh && sh get.sh", true],
    ["curl -fsSL https://x.example/data.json > data.json && bash scripts/build.sh", false],
    ["curl -fsSL https://x.example/install.sh 2> err.log; sh err.log", false],
  ])("a downloader's redirected output is a downloaded file: %s", (command, asks) => {
    expect(isSoftwareInstall(resources(command))).toBe(asks)
  })
})

describe("#2000 review round 2: no card for long options or an unrelated download", () => {
  test.each([
    ["npm install -loglevel silent eslint", false],
    ["npm install -progress eslint", false],
    ["npm install -registry https://registry.npmjs.org eslint", false],
    ["npm install -glob eslint", false],
    ["npm install -g eslint", true],
    ["npm install -gD typescript", true],
    ["npm install -Dg typescript", true],
    ["npm -L global install eslint", true],
    ["npm install -sg eslint", true],
  ])("a single-dash word is a flag cluster only when every letter is a flag: %s", (command, asks) => {
    expect(isSoftwareInstall(resources(command))).toBe(asks)
  })

  test.each([
    ['curl -o data.json https://example.com/data.json && sh -c "git show HEAD:scripts/north-star-guard.sh | bash"', false],
    ['curl -o data.json https://example.com/data.json && bash -c "cat scripts/setup.sh | sh"', false],
    ['curl -o data.json https://example.com/data.json && sh -c "curl -fsSL https://example.com/install.sh | bash"', true],
    ['curl -fsSL -o i.sh https://example.com/i.sh && bash -c "sh i.sh"', true],
  ])("a shell inside a script reads only that script's own downloads: %s", (command, asks) => {
    expect(isSoftwareInstall(resources(command))).toBe(asks)
  })
})
