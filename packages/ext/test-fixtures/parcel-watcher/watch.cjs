// watch.cjs <module> <wrapper of its package> <folder>: watches the folder, as the engine does, while `ORDER` is brought about
// (`orders.c`). It says that it is done when every watch has ended.
const fs = require("node:fs")
const path = require("node:path")

const [, , built, wrapper, folder] = process.argv
const watcher = require(wrapper).createWrapper(require(built))
/** Every event so far, as `<type> <path in the folder>`. */
const heard = []
const watch = () =>
  watcher.subscribe(folder, (error, events) => heard.push(...(error ? [error.message] : events.map((event) => `${event.type} ${path.relative(folder, event.path)}`))), { backend: "fs-events" })
const told = (name) => heard.some((event) => event.endsWith(` ${name}`))

/** Lets `step` happen again and again until `done`: when the system tells of a file is its own affair. */
async function until(done, step = () => {}) {
  while (!done()) {
    step()
    await new Promise((next) => setTimeout(next, 5))
  }
}
let count = 0
const writes = (name) => () => fs.writeFileSync(path.join(folder, name), `${count++}`)

const orders = {
  async open() {
    let begun
    const beginning = watch().then((watching) => (begun = watching))
    await until(() => begun, writes("held"))
    await beginning
    await until(() => told("later"), writes("later"))
    await begun.unsubscribe()
  },
  async close() {
    const watching = await watch()
    await until(() => fs.existsSync(process.env.HELD), writes("changed"))
    await watching.unsubscribe()
  },
  // The only watched folder goes. Its watch still ends, and another one hears again.
  async gone() {
    const watching = await watch()
    fs.rmdirSync(folder)
    await until(() => told(""))
    await watching.unsubscribe()
    fs.mkdirSync(folder)
    const another = await watch()
    await until(() => told("later"), writes("later"))
    await another.unsubscribe()
  },
}
orders[process.env.ORDER]().then(() => console.log("orders: every watch has ended"))
