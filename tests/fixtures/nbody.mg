fn init_solar_system(mut x: [f64], mut y: [f64], mut z: [f64], mut vx: [f64], mut vy: [f64], mut vz: [f64], mut mass: [f64]) {
    let pi: f64 = 3.141592653589793
    let solar_mass: f64 = 4.0 * pi * pi
    let days_per_year: f64 = 365.24
    x[0] = 0.0
    y[0] = 0.0
    z[0] = 0.0
    vx[0] = 0.0
    vy[0] = 0.0
    vz[0] = 0.0
    mass[0] = solar_mass
    x[1] = 4.841431442464721
    y[1] = -1.1603200440274284
    z[1] = -0.10362204447112311
    vx[1] = 0.001660076642744037 * days_per_year
    vy[1] = 0.007699011184197404 * days_per_year
    vz[1] = -0.0000690460016972063 * days_per_year
    mass[1] = 0.0009547919384243266 * solar_mass
    x[2] = 8.34336671824458
    y[2] = 4.124798564124305
    z[2] = -0.4035234171143214
    vx[2] = -0.002767425107268624 * days_per_year
    vy[2] = 0.004998528012349172 * days_per_year
    vz[2] = 0.000023041729757376393 * days_per_year
    mass[2] = 0.0002858859806661308 * solar_mass
    x[3] = 12.894369562139131
    y[3] = -15.111151401698631
    z[3] = -0.22330757889265573
    vx[3] = 0.002964601375647616 * days_per_year
    vy[3] = 0.0023784717395948095 * days_per_year
    vz[3] = -0.000029658956854023756 * days_per_year
    mass[3] = 0.00004366244043351563 * solar_mass
    x[4] = 15.379697114850917
    y[4] = -25.919314609987964
    z[4] = 0.17925877295037118
    vx[4] = 0.0026806777249038932 * days_per_year
    vy[4] = 0.001628241700382423 * days_per_year
    vz[4] = -0.00009515922545197159 * days_per_year
    mass[4] = 0.000051513890204661145 * solar_mass
    let mut px: f64 = 0.0
    let mut py: f64 = 0.0
    let mut pz: f64 = 0.0
    for i in range(5) {
        px = px + vx[i] * mass[i]
        py = py + vy[i] * mass[i]
        pz = pz + vz[i] * mass[i]
    }
    vx[0] = -px / solar_mass
    vy[0] = -py / solar_mass
    vz[0] = -pz / solar_mass
}

fn advance(mut x: [f64], mut y: [f64], mut z: [f64], mut vx: [f64], mut vy: [f64], mut vz: [f64], mass: [f64], dt: f64) {
    let n: i32 = 5
    for i in range(n) {
        let xi = x[i]
        let yi = y[i]
        let zi = z[i]
        let mut vxi = vx[i]
        let mut vyi = vy[i]
        let mut vzi = vz[i]
        let mi = mass[i]
        for j in range(i + 1, n) {
            let dx = xi - x[j]
            let dy = yi - y[j]
            let dz = zi - z[j]
            let d2 = dx * dx + dy * dy + dz * dz
            let dist = sqrt(d2)
            let mag = dt / (d2 * dist)
            let mj = mass[j] * mag
            vxi = vxi - dx * mj
            vyi = vyi - dy * mj
            vzi = vzi - dz * mj
            let mim = mi * mag
            vx[j] = vx[j] + dx * mim
            vy[j] = vy[j] + dy * mim
            vz[j] = vz[j] + dz * mim
        }
        vx[i] = vxi
        vy[i] = vyi
        vz[i] = vzi
    }
    for i in range(n) {
        x[i] = x[i] + dt * vx[i]
        y[i] = y[i] + dt * vy[i]
        z[i] = z[i] + dt * vz[i]
    }
}

fn energy(x: [f64], y: [f64], z: [f64], vx: [f64], vy: [f64], vz: [f64], mass: [f64]) -> f64 {
    let mut e: f64 = 0.0
    for i in range(5) {
        e = e + 0.5 * mass[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i])
        for j in range(i + 1, 5) {
            let dx = x[i] - x[j]
            let dy = y[i] - y[j]
            let dz = z[i] - z[j]
            let dist = sqrt(dx * dx + dy * dy + dz * dz)
            e = e - mass[i] * mass[j] / dist
        }
    }
    return e
}

fn nbody_init_energy() -> f64 {
    let mut e: f64 = 0.0
    arena {
        let mut x: [f64] = arena.slice(5, 0.0)
        let mut y: [f64] = arena.slice(5, 0.0)
        let mut z: [f64] = arena.slice(5, 0.0)
        let mut vx: [f64] = arena.slice(5, 0.0)
        let mut vy: [f64] = arena.slice(5, 0.0)
        let mut vz: [f64] = arena.slice(5, 0.0)
        let mut mass: [f64] = arena.slice(5, 0.0)
        init_solar_system(x, y, z, vx, vy, vz, mass)
        e = energy(x, y, z, vx, vy, vz, mass)
    }
    return e
}

fn bench_nbody(steps: i64) -> f64 {
    let mut e: f64 = 0.0
    arena {
        let mut x: [f64] = arena.slice(5, 0.0)
        let mut y: [f64] = arena.slice(5, 0.0)
        let mut z: [f64] = arena.slice(5, 0.0)
        let mut vx: [f64] = arena.slice(5, 0.0)
        let mut vy: [f64] = arena.slice(5, 0.0)
        let mut vz: [f64] = arena.slice(5, 0.0)
        let mut mass: [f64] = arena.slice(5, 0.0)
        init_solar_system(x, y, z, vx, vy, vz, mass)
        for s in range(steps) {
            advance(x, y, z, vx, vy, vz, mass, 0.01)
        }
        e = energy(x, y, z, vx, vy, vz, mass)
    }
    return e
}

fn main() needs { io } {
    let e0 = nbody_init_energy()
    let e1 = bench_nbody(5000000)
    print(f"{fmt_f64(e0, 9)}/{fmt_f64(e1, 9)}")
}

test "nbody solar system conservation and math builtins" {
    let e0 = nbody_init_energy()
    assert fmt_f64(e0, 9) == "-0.169075164"
    let e_small = bench_nbody(1000)
    assert abs_f64(e_small - e0) < 0.0001
    assert min_f64(3.5, 2.5) == 2.5
    assert max_f64(3.5, 2.5) == 3.5
    assert abs(-42) == 42
    assert abs_f64(sqrt(9.0) - 3.0) < 0.000000000001
}
