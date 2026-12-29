const assert = require('node:assert/strict')
const { readFileSync } = require('node:fs')
const [scores, inputs] = process.argv.slice(2)

function run(path, text, args) {
    const module = new WebAssembly.Module(readFileSync(path))
    assert.deepEqual(WebAssembly.Module.imports(module).map(i => [i.module, i.name, i.kind]).sort(),
        [1, 2, 3, 4, 5].map(n => ['magic.v1', String(n), 'function']))
    const output = []
    const errors = []
    const argv = Buffer.from(args.map(a => a + '\0').join(''))
    let stdin = Buffer.from(text)
    let status = 0
    const stop = Symbol()
    const bytes = range => new Uint8Array(instance.exports.memory.buffer, Number(range & 4294967295n), Number(range >> 32n))
    const line = dest => (request, reply) => {
        assert.equal(reply, 0n)
        dest.push(Buffer.from(bytes(request)).toString())
        return 0
    }
    function read(data, request, reply) {
        assert.equal(request, 0n)
        if (reply) {
            assert.equal(bytes(reply).length, data.length)
            bytes(reply).set(data)
        }
        return data.length
    }
    const instance = new WebAssembly.Instance(module, {
        'magic.v1': {
            1: line(output),
            2: line(errors),
            3(request, reply) {
                const size = read(stdin, request, reply)
                if (reply) stdin = Buffer.alloc(0)
                return size
            },
            4: (request, reply) => read(argv, request, reply),
            5(request, reply) {
                assert.equal(reply, 0n)
                assert.equal(bytes(request).length, 1)
                status = bytes(request)[0]
                throw stop
            }
        }
    })
    assert.equal(instance.exports['magic.needs.io'].value, 1)
    try {
        instance.exports.main()
    } catch (err) {
        if (err !== stop) throw err
    }
    return [output, errors, status]
}

assert.deepEqual(run(scores, 'Mia,-1\r\n\nZoë,8\nAda,8\n', []), [['8 Ada', '8 Zoë', '-1 Mia'], [], 0])
assert.deepEqual(run(scores, 'Mia,-1\nZoë,8\n', ['--names']), [['Zoë', 'Mia'], [], 0])
assert.deepEqual(run(scores, 'Ada,0\nbad', []), [[], ['line 2 expected name,points'], 2])
assert.deepEqual(run(inputs, '雪\0', ['a b', '猫', '', '--json']), [['3 a b', '3 猫', '0 ', '6 --json', '4'], ['done'], 0])
assert.deepEqual(run(inputs, '', []), [['0'], ['done'], 0])
