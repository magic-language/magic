const assert = require('node:assert/strict')
const bytes = require('node:fs').readFileSync(process.argv[2])
const {memory, order, fields, lines, parse_as, invalid} = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports
let seed = 731
function random() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    return seed
}

function pack(start, count) {
    return BigInt(count) << 32n | BigInt(start)
}

function input(s, start = 32768) {
    const bytes = Buffer.from(s)
    new Uint8Array(memory.buffer, start, bytes.length).set(bytes)
    return pack(start, bytes.length)
}

function expected(parts) {
    let value = 0
    for (const part of parts) {
        const bytes = Buffer.from(part)
        value = (value * 257 + bytes.length + 1) % 1000000007
        for (const byte of bytes) value = (value * 257 + byte) % 1000000007
    }
    return BigInt(value)
}

const alphabet = ['é', '雪', '🦉', 'a', ':', '::', ',', '\r\n', '\r', '\n', ' ', '\u0000', 'e\u0301']
for (let round = 0; round < 1000; ++round) {
    const count = random() % 129
    const data = new BigInt64Array(memory.buffer, 40960, count)
    for (let i = 0; i < count; ++i) data[i] = BigInt(random() % 71 - 35)
    if (count > 1) {
        data[0] = -(1n << 63n)
        data[1] = (1n << 63n) - 1n
    }
    const sorted = data.slice().sort()
    order(pack(data.byteOffset, data.length))
    assert.deepEqual(data, sorted)

    const text = Array.from({length: random() % 41}, () => alphabet[random() % alphabet.length]).join('')
    const sep = round % 7 === 0 ? '' : alphabet[random() % alphabet.length]
    const parts = sep === '' ? ['', ...text, ''] : text.split(sep)
    const rows = text.split(/\r?\n/)
    if (rows.at(-1) === '') rows.pop()
    assert.equal(fields(input(text), input(sep, 36864)), expected(parts), JSON.stringify({text, sep}))
    assert.equal(lines(input(text)), expected(rows), JSON.stringify(text))

    const n = BigInt.asIntN(64, BigInt(random()) << 32n | BigInt(random()))
    assert.equal(parse_as(input(String(n)), n), 1)
    assert.equal(invalid(input(n + 'x')), 1)
    assert.equal(invalid(input(String((1n << 64n) + n))), 1)
}
console.log('1000 deterministic sorting, splitting, line and decimal cases passed')
