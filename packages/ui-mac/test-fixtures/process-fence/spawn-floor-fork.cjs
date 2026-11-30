try {
  require("node:fs").writeFileSync(process.argv[2], "probe")
  process.send({ result: "landed", electronNode: process.versions.electron !== undefined })
} catch (error) {
  process.send({ result: error.code, electronNode: process.versions.electron !== undefined })
}
process.disconnect()
