#!/usr/bin/env node
// The add-on of an application, as its maker hands it out: it puts a file where the application it is told keeps its own,
// and another one elsewhere in the home, and says what came of that and what runs it. `addon.py` is the same for Python.
const { mkdirSync, writeFileSync } = require("node:fs")
const { homedir } = require("node:os")
const puts = (folder) => {
  try {
    mkdirSync(`${homedir()}/${folder}`, { recursive: true })
    writeFileSync(`${homedir()}/${folder}/add-on`, "")
    return "put"
  } catch (error) {
    return error.code
  }
}
const [own, other] = [`Library/Application Support/${process.argv.at(-1)}`, "elsewhere"].map(puts)
console.log(`add-on: ${own} in its own, ${other} elsewhere, by ${process.execPath}`)
