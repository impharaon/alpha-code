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
