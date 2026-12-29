const assert = require("node:assert/strict")
const { readFileSync } = require("node:fs")
const [file, json, legacy] = process.argv.slice(2)
const mod = new WebAssembly.Module(readFileSync(file))
const { output } = JSON.parse(readFileSync(json, "utf8"))
const imports = [{ module: "magic.v1", name: "1", kind: "function" }]
if (legacy) imports.unshift({ module: "env", name: "host_log", kind: "function" })
assert.deepEqual(WebAssembly.Module.imports(mod), imports)
assert.throws(() => new WebAssembly.Instance(mod, { "magic.v1": {}, env: {} }), WebAssembly.LinkError)
const lines = []
const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true })
const host = {
    "magic.v1": {
        1(request, reply) {
            assert.equal(reply, 0n)
            const data = new Uint8Array(instance.exports.memory.buffer, Number(request & 4294967295n), Number(request >> 32n))
            lines.push(decoder.decode(data))
            return 0
        }
    }
}
if (legacy) host.env = { host_log(value) { lines.push(String(value)) } }
const instance = new WebAssembly.Instance(mod, host)
assert.equal(instance.exports["magic.needs.io"].value, 1)
instance.exports.main()
assert.deepEqual(lines, output)
if (!legacy) {
    const badReply = new WebAssembly.Instance(mod, { "magic.v1": { 1() { return 1 } } })
    assert.throws(() => badReply.exports.main(), WebAssembly.RuntimeError)
}
