package io.github.yawasau.speedbackup.webview

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import kotlinx.coroutines.isActive
import kotlin.math.*

private const val MAX_FACE_VERTS = 48
private val DEPTH_COMPARATOR = Comparator<ProjectedFace> { a, b -> a.depth.compareTo(b.depth) }

private data class Quat(val w: Float, val x: Float, val y: Float, val z: Float)

private fun qNorm(w: Float, x: Float, y: Float, z: Float): Quat {
    val l = sqrt(w * w + x * x + y * y + z * z).let { if (it < 1e-6f) 1f else it }
    return Quat(w / l, x / l, y / l, z / l)
}

private fun qMul(a: Quat, b: Quat): Quat = Quat(
    a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
    a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
    a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
)

private fun qAxisAngle(ax: Float, ay: Float, az: Float, rad: Float): Quat {
    val l = sqrt(ax * ax + ay * ay + az * az).let { if (it < 1e-6f) 1f else it }
    val half = rad * 0.5f
    val s = sin(half)
    return Quat(cos(half), (ax / l) * s, (ay / l) * s, (az / l) * s)
}

private fun qSlerp(a: Quat, bIn: Quat, t: Float): Quat {
    var dot = a.w * bIn.w + a.x * bIn.x + a.y * bIn.y + a.z * bIn.z
    val b = if (dot < 0f) {
        dot = -dot
        Quat(-bIn.w, -bIn.x, -bIn.y, -bIn.z)
    } else bIn
    if (dot > 0.9995f) {
        return qNorm(
            a.w + t * (b.w - a.w),
            a.x + t * (b.x - a.x),
            a.y + t * (b.y - a.y),
            a.z + t * (b.z - a.z),
        )
    }
    val th = acos(dot.coerceIn(-1f, 1f))
    val s = sin(th)
    val wa = sin((1f - t) * th) / s
    val wb = sin(t * th) / s
    return qNorm(wa * a.w + wb * b.w, wa * a.x + wb * b.x, wa * a.y + wb * b.y, wa * a.z + wb * b.z)
}

private enum class FaceStyle { SOLID, METALLIC_GLOSS, BOLT_SHADOW, LED_GLOW }

private class Face3D(
    val xs: FloatArray,
    val ys: FloatArray,
    val zs: FloatArray,
    val r: Int,
    val g: Int,
    val b: Int,
    val alpha: Float = 1f,
    val strokeColor: Color? = null,
    val strokeWidth: Float = 0f,
    val spec: Float = 0.24f,
    val bias: Float = 0f,
    val style: FaceStyle = FaceStyle.SOLID,
    val glowColor: Color? = null,
) {
    init {
        require(xs.size in 3..MAX_FACE_VERTS && ys.size == xs.size && zs.size == xs.size)
    }
}

private object BrandLogo3DMesh {
    val heroQ: Quat = qMul(qAxisAngle(0f, 1f, 0f, -0.32f), qAxisAngle(1f, 0f, 0f, 0.20f)).let {
        qNorm(it.w, it.x, it.y, it.z)
    }
    val faces: List<Face3D> = buildFaces()

    private fun normX(x: Float): Float = ((x - 256f) / 256f) * 0.86f
    private fun normY(y: Float): Float = ((y - 256f) / 256f) * 0.86f

    private fun roundedRect(x0: Float, y0: Float, x1: Float, y1: Float, r: Float, seg: Int): List<Pair<Float, Float>> {
        val out = ArrayList<Pair<Float, Float>>((seg + 1) * 4)
        val corners = arrayOf(
            floatArrayOf(x1 - r, y0 + r, (-PI / 2).toFloat(), 0f),
            floatArrayOf(x1 - r, y1 - r, 0f, (PI / 2).toFloat()),
            floatArrayOf(x0 + r, y1 - r, (PI / 2).toFloat(), PI.toFloat()),
            floatArrayOf(x0 + r, y0 + r, PI.toFloat(), (PI * 1.5).toFloat()),
        )
        for (c in corners) {
            for (i in 0..seg) {
                val a = c[2] + (c[3] - c[2]) * (i.toFloat() / seg)
                out.add((c[0] + cos(a) * r) to (c[1] + sin(a) * r))
            }
        }
        return out
    }

    private fun circle(cx: Float, cy: Float, r: Float, seg: Int): List<Pair<Float, Float>> =
        List(seg) { i ->
            val a = (i.toFloat() / seg) * (2.0 * PI).toFloat()
            (cx + cos(a) * r) to (cy + sin(a) * r)
        }

    private fun makeFace(
        pts: List<Triple<Float, Float, Float>>,
        rgb: Int,
        alpha: Float = 1f,
        strokeColor: Color? = null,
        strokeWidth: Float = 0f,
        spec: Float = 0.24f,
        bias: Float = 0f,
        style: FaceStyle = FaceStyle.SOLID,
        glowColor: Color? = null,
    ): Face3D {
        val n = pts.size
        val xs = FloatArray(n)
        val ys = FloatArray(n)
        val zs = FloatArray(n)
        for (i in 0 until n) {
            xs[i] = pts[i].first
            ys[i] = pts[i].second
            zs[i] = pts[i].third
        }
        return Face3D(
            xs, ys, zs,
            (rgb shr 16) and 0xff, (rgb shr 8) and 0xff, rgb and 0xff,
            alpha, strokeColor, strokeWidth, spec, bias, style, glowColor,
        )
    }

    private fun addRingBridge(
        dst: MutableList<Face3D>,
        ringA: List<Pair<Float, Float>>,
        zA: Float,
        ringB: List<Pair<Float, Float>>,
        zB: Float,
        rgb: Int,
        spec: Float,
        bias: Float,
    ) {
        val n = ringA.size
        for (i in 0 until n) {
            val j = (i + 1) % n
            val a1 = ringA[i]
            val a2 = ringA[j]
            val b1 = ringB[i]
            val b2 = ringB[j]
            dst.add(
                makeFace(
                    listOf(
                        Triple(a1.first, a1.second, zA),
                        Triple(b1.first, b1.second, zB),
                        Triple(b2.first, b2.second, zB),
                        Triple(a2.first, a2.second, zA),
                    ),
                    rgb,
                    spec = spec,
                    bias = bias,
                )
            )
        }
    }

    private fun extrude(
        dst: MutableList<Face3D>,
        pts2d: List<Pair<Float, Float>>,
        zBack: Float,
        zFront: Float,
        frontRgb: Int,
        sideRgb: Int,
        backRgb: Int,
        strokeColor: Color? = null,
        strokeWidth: Float = 0f,
        spec: Float = 0.22f,
        bias: Float = 0f,
        frontStyle: FaceStyle = FaceStyle.SOLID,
        glowColor: Color? = null,
    ) {
        val n = pts2d.size
        dst.add(makeFace(pts2d.map { Triple(it.first, it.second, zFront) }, frontRgb, 1f, strokeColor, strokeWidth, spec, bias, frontStyle, glowColor))
        dst.add(makeFace(pts2d.asReversed().map { Triple(it.first, it.second, zBack) }, backRgb, 1f, strokeColor, strokeWidth, spec * 0.75f, bias))
        for (i in 0 until n) {
            val p1 = pts2d[i]
            val p2 = pts2d[(i + 1) % n]
            dst.add(
                makeFace(
                    listOf(
                        Triple(p1.first, p1.second, zFront),
                        Triple(p1.first, p1.second, zBack),
                        Triple(p2.first, p2.second, zBack),
                        Triple(p2.first, p2.second, zFront),
                    ),
                    sideRgb,
                    spec = 0.34f,
                    bias = bias - 0.002f,
                )
            )
        }
    }

    private fun buildFaces(): List<Face3D> {
        val out = ArrayList<Face3D>(320)

        // 1. CNC-chamfered anodized dark chassis (#0D1117 family) with front & back 45-deg bevels
        val outerPts = roundedRect(-0.92f, -0.92f, 0.92f, 0.92f, 0.34f, 8)
        val bevelPts = roundedRect(-0.875f, -0.875f, 0.875f, 0.875f, 0.305f, 8)
        val zFrontTop = 0.065f
        val zFrontMid = 0.025f
        val zBackMid = -0.145f
        val zBackTop = -0.185f

        // Front metallic glossy face + front chamfer + side band + back chamfer + back face
        out.add(makeFace(bevelPts.map { Triple(it.first, it.second, zFrontTop) }, 0x111720, strokeColor = Color(0xFF283447), strokeWidth = 1.1f, spec = 0.34f, style = FaceStyle.METALLIC_GLOSS))
        addRingBridge(out, bevelPts, zFrontTop, outerPts, zFrontMid, 0x354459, spec = 0.52f, bias = -0.001f)
        addRingBridge(out, outerPts, zFrontMid, outerPts, zBackMid, 0x243040, spec = 0.36f, bias = -0.002f)
        addRingBridge(out, outerPts, zBackMid, bevelPts, zBackTop, 0x2C3A4D, spec = 0.48f, bias = -0.001f)
        out.add(makeFace(bevelPts.asReversed().map { Triple(it.first, it.second, zBackTop) }, 0x10161F, strokeColor = Color(0xFF263244), strokeWidth = 1.1f, spec = 0.28f, style = FaceStyle.METALLIC_GLOSS))

        // Refined machined backplate: concentric metallic frame, 4 micro corner rivets, recessed bolt
        val backZ = zBackTop - 0.007f
        val backRing = roundedRect(-0.66f, -0.66f, 0.66f, 0.66f, 0.20f, 5)
        out.add(makeFace(backRing.asReversed().map { Triple(it.first, it.second, backZ) }, 0x161E29, strokeColor = Color(0xFF334359), strokeWidth = 1.3f, spec = 0.24f, bias = 0.01f, style = FaceStyle.METALLIC_GLOSS))
        val rivetOffsets = arrayOf(-0.52f to -0.52f, 0.52f to -0.52f, -0.52f to 0.52f, 0.52f to 0.52f)
        for ((rx, ry) in rivetOffsets) {
            val rivet = circle(rx, ry, 0.032f, 8)
            out.add(makeFace(rivet.asReversed().map { Triple(it.first, it.second, backZ - 0.005f) }, 0x4E617A, spec = 0.55f, bias = 0.018f))
        }
        val rawBolt = listOf(300f to 96f, 204f to 274f, 262f to 274f, 232f to 420f, 340f to 226f, 280f to 226f)
        val backBolt = rawBolt.map { (x, y) ->
            Triple(normX(512f - x) * 0.56f, normY(y) * 0.56f, backZ - 0.009f)
        }.asReversed()
        out.add(makeFace(backBolt, 0x2F3F54, strokeColor = Color(0xFF7FA326), strokeWidth = 1.3f, spec = 0.42f, bias = 0.025f, style = FaceStyle.METALLIC_GLOSS))

        // 2. Three stacked 3D server racks with glossy tops & glowing status LEDs
        val rackZ0 = 0.095f
        val rackZ1 = 0.190f
        val rackRad = (22f / 256f) * 0.86f
        val ledRad = (10f / 256f) * 0.86f
        val racks = arrayOf(
            intArrayOf(132, 200, 0x2A3545, 0x1A222E, 0x7EC8FF, 166),
            intArrayOf(222, 290, 0x3B495E, 0x243040, 0x9EE2FF, 256),
            intArrayOf(312, 380, 0x50617A, 0x334154, 0xC6F432, 346),
        )
        for (r in racks) {
            val pts = roundedRect(normX(116f), normY(r[0].toFloat()), normX(396f), normY(r[1].toFloat()), rackRad, 5)
            extrude(
                out, pts, rackZ0, rackZ1,
                frontRgb = r[2], sideRgb = r[3], backRgb = 0x1A222D,
                strokeColor = Color(0x38FFFFFF), strokeWidth = 0.7f,
                spec = 0.30f, bias = 0.02f, frontStyle = FaceStyle.METALLIC_GLOSS,
            )
            // Subtle LED jewel with ambient bloom
            val ledPts = circle(normX(150f), normY(r[5].toFloat()), ledRad, 10)
            out.add(
                makeFace(
                    ledPts.map { Triple(it.first, it.second, rackZ1 + 0.008f) },
                    r[4],
                    spec = 0.65f,
                    bias = 0.045f,
                    style = FaceStyle.LED_GLOW,
                    glowColor = Color(0xFF000000 or r[4].toLong()),
                )
            )
        }

        // 3. Soft projected drop-shadow cast by the floating bolt onto the server racks
        val boltPts = rawBolt.map { (x, y) -> normX(x) to normY(y) }
        val shadowPts = boltPts.map { (x, y) -> Triple(x + 0.045f, y + 0.055f, rackZ1 + 0.014f) }
        out.add(makeFace(shadowPts, 0x05080D, alpha = 0.42f, spec = 0f, bias = 0.052f, style = FaceStyle.BOLT_SHADOW))

        // 4. Floating 3D neon-lime lightning bolt with glossy sheen & subtle outer bloom
        val boltZ0 = 0.305f
        val boltZ1 = 0.405f
        extrude(
            out,
            boltPts,
            boltZ0,
            boltZ1,
            frontRgb = 0xC6F432,
            sideRgb = 0x7BA314,
            backRgb = 0x9BC41E,
            strokeColor = Color(0xFF0D1117),
            strokeWidth = 2.0f,
            spec = 0.55f,
            bias = 0.07f,
            frontStyle = FaceStyle.METALLIC_GLOSS,
            glowColor = Color(0xFFC6F432),
        )
        return out
    }
}

private class ProjectedFace {
    var count: Int = 0
    val px = FloatArray(MAX_FACE_VERTS)
    val py = FloatArray(MAX_FACE_VERTS)
    var minX: Float = 0f
    var maxX: Float = 0f
    var minY: Float = 0f
    var maxY: Float = 0f
    var cx: Float = 0f
    var cy: Float = 0f
    var depth: Float = 0f
    var fill: Color = Color.Transparent
    var highlight: Color = Color.Transparent
    var shadow: Color = Color.Transparent
    var strokeColor: Color? = null
    var strokeWidth: Float = 0f
    var style: FaceStyle = FaceStyle.SOLID
    var glowColor: Color? = null
    var specIntensity: Float = 0f
}

private fun shadeTriple(
    r: Int, g: Int, b: Int, alpha: Float,
    nx: Float, ny: Float, nz: Float, specBoost: Float,
    out: ProjectedFace,
) {
    val lx = -0.44f
    val ly = -0.54f
    val lz = 0.72f
    val dot = max(0f, nx * lx + ny * ly + nz * lz)
    val rim = max(0f, nx * 0.56f + ny * 0.44f - nz * 0.25f) * 0.20f
    val diffuse = 0.54f + dot * 0.54f + rim
    val hx = lx
    val hy = ly
    val hz = lz + 1f
    val hl = sqrt(hx * hx + hy * hy + hz * hz)
    val ndoth = max(0f, (nx * hx + ny * hy + nz * hz) / hl)
    val spec = ndoth.pow(24) * specBoost
    val spec255 = spec * 255f

    val cr = (r * diffuse + spec255).toInt().coerceIn(0, 255)
    val cg = (g * diffuse + spec255).toInt().coerceIn(0, 255)
    val cb = (b * diffuse + spec255).toInt().coerceIn(0, 255)
    out.fill = Color(cr, cg, cb, (alpha * 255f).toInt().coerceIn(0, 255))
    out.specIntensity = spec

    if (out.style == FaceStyle.METALLIC_GLOSS) {
        val hiBoost = 28f + spec * 90f
        out.highlight = Color(
            (cr + hiBoost).toInt().coerceIn(0, 255),
            (cg + hiBoost).toInt().coerceIn(0, 255),
            (cb + hiBoost).toInt().coerceIn(0, 255),
            255,
        )
        out.shadow = Color(
            (cr * 0.78f).toInt().coerceIn(0, 255),
            (cg * 0.80f).toInt().coerceIn(0, 255),
            (cb * 0.84f).toInt().coerceIn(0, 255),
            255,
        )
    }
}

/** High-detail pure Compose Canvas interactive 3D SpeedBackup logo with CNC bevels, sheen, and quaternion trackball. */
@Composable
internal fun NativeBrandLogo3D(modifier: Modifier, playing: Boolean) {
    var q by remember { mutableStateOf(BrandLogo3DMesh.heroQ) }
    var targetQ by remember { mutableStateOf<Quat?>(null) }
    var velX by remember { mutableFloatStateOf(0f) }
    var velY by remember { mutableFloatStateOf(0f) }
    var dragging by remember { mutableStateOf(false) }

    LaunchedEffect(playing) {
        if (!playing) return@LaunchedEffect
        var last = withFrameNanos { it }
        while (isActive) {
            val now = withFrameNanos { it }
            val dt = ((now - last) / 16_666_667f).coerceIn(0.25f, 2.5f)
            last = now
            val tq = targetQ
            if (tq != null) {
                val next = qSlerp(q, tq, (0.14f * dt).coerceAtMost(0.5f))
                val dot = abs(next.w * tq.w + next.x * tq.x + next.y * tq.y + next.z * tq.z)
                if (dot > 0.9996f) {
                    q = tq
                    targetQ = null
                } else {
                    q = next
                }
            } else if (!dragging) {
                if (hypot(velX, velY) > 0.0005f) {
                    val qy = qAxisAngle(0f, 1f, 0f, velX * dt)
                    val qx = qAxisAngle(1f, 0f, 0f, -velY * dt)
                    q = qMul(qMul(qy, qx), q).let { qNorm(it.w, it.x, it.y, it.z) }
                    val decay = 0.94f.pow(dt)
                    velX *= decay
                    velY *= decay
                } else {
                    val idle = qAxisAngle(0f, 1f, 0f, 0.0085f * dt)
                    q = qMul(idle, q).let { qNorm(it.w, it.x, it.y, it.z) }
                }
            }
        }
    }

    val pool = remember { Array(BrandLogo3DMesh.faces.size) { ProjectedFace() } }
    val visible = remember { ArrayList<ProjectedFace>(BrandLogo3DMesh.faces.size) }
    val path = remember { Path() }
    val tx = remember { FloatArray(MAX_FACE_VERTS) }
    val ty = remember { FloatArray(MAX_FACE_VERTS) }
    val tz = remember { FloatArray(MAX_FACE_VERTS) }

    Canvas(
        modifier = modifier
            .pointerInput(Unit) {
                var lastTapMs = 0L
                val slopPx = viewConfiguration.touchSlop
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    var moved = 0f
                    var isDragging = false
                    var lastMoveMs = 0L
                    targetQ = null
                    velX = 0f
                    velY = 0f
                    try {
                        while (true) {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id } ?: break
                            if (!change.pressed) break
                            val delta = change.positionChange()
                            moved += hypot(delta.x, delta.y)
                            if (!isDragging && moved > slopPx) {
                                isDragging = true
                                dragging = true
                            }
                            if (isDragging) {
                                change.consume()
                                val sens = 0.012f
                                val dx = delta.x * sens
                                val dy = delta.y * sens
                                velX = velX * 0.45f + dx * 0.55f
                                velY = velY * 0.45f + dy * 0.55f
                                lastMoveMs = change.uptimeMillis
                                val qy = qAxisAngle(0f, 1f, 0f, dx)
                                val qx = qAxisAngle(1f, 0f, 0f, -dy)
                                q = qMul(qMul(qy, qx), q).let { qNorm(it.w, it.x, it.y, it.z) }
                            }
                        }
                        if (!isDragging) {
                            val now = android.os.SystemClock.uptimeMillis()
                            if (now - lastTapMs <= 280L) {
                                targetQ = BrandLogo3DMesh.heroQ
                                velX = 0f
                                velY = 0f
                                lastTapMs = 0L
                            } else {
                                lastTapMs = now
                            }
                        } else if (android.os.SystemClock.uptimeMillis() - lastMoveMs > 90L) {
                            velX = 0f
                            velY = 0f
                        }
                    } finally {
                        dragging = false
                    }
                }
            }
    ) {
        val w = size.width
        val h = size.height
        if (w <= 1f || h <= 1f) return@Canvas
        val cur = q
        val xx = cur.x * cur.x
        val yy = cur.y * cur.y
        val zz = cur.z * cur.z
        val xy = cur.x * cur.y
        val xz = cur.x * cur.z
        val yz = cur.y * cur.z
        val xw = cur.x * cur.w
        val yw = cur.y * cur.w
        val zw = cur.z * cur.w

        val m0 = 1f - 2f * (yy + zz)
        val m1 = 2f * (xy - zw)
        val m2 = 2f * (xz + yw)
        val m3 = 2f * (xy + zw)
        val m4 = 1f - 2f * (xx + zz)
        val m5 = 2f * (yz - xw)
        val m6 = 2f * (xz - yw)
        val m7 = 2f * (yz + xw)
        val m8 = 1f - 2f * (xx + yy)

        val cx = w * 0.5f
        val cy = h * 0.48f
        val scale = min(w, h) * 0.365f
        val camZ = 4.2f

        // Soft ambient contact shadow beneath the floating 3D badge
        drawOval(
            brush = Brush.radialGradient(
                colors = listOf(Color(0x42000000), Color.Transparent),
                center = Offset(cx, cy + scale * 1.12f),
                radius = scale * 0.95f,
            ),
            topLeft = Offset(cx - scale * 0.92f, cy + scale * 0.92f),
            size = androidx.compose.ui.geometry.Size(scale * 1.84f, scale * 0.40f),
        )

        visible.clear()
        val mesh = BrandLogo3DMesh.faces
        for (fi in mesh.indices) {
            val face = mesh[fi]
            val n = face.xs.size
            var ax = 0f
            var ay = 0f
            var avgZ = 0f
            for (i in 0 until n) {
                val x = face.xs[i]
                val y = face.ys[i]
                val z = face.zs[i]
                val rx = m0 * x + m1 * y + m2 * z
                val ry = m3 * x + m4 * y + m5 * z
                val rz = m6 * x + m7 * y + m8 * z
                tx[i] = rx
                ty[i] = ry
                tz[i] = rz
                ax += rx
                ay += ry
                avgZ += rz
            }
            var nx = 0f
            var ny = 0f
            var nz = 0f
            for (i in 0 until n) {
                val j = if (i + 1 == n) 0 else i + 1
                nx += (ty[i] - ty[j]) * (tz[i] + tz[j])
                ny += (tz[i] - tz[j]) * (tx[i] + tx[j])
                nz += (tx[i] - tx[j]) * (ty[i] + ty[j])
            }
            val nl = sqrt(nx * nx + ny * ny + nz * nz)
            if (nl < 1e-6f) continue
            nx /= nl
            ny /= nl
            nz /= nl
            ax /= n
            ay /= n
            avgZ /= n

            // Perspective backface culling
            if (nx * (-ax) + ny * (-ay) + nz * (camZ - avgZ) <= 0f) continue

            val slot = pool[fi]
            slot.count = n
            var mnX = Float.POSITIVE_INFINITY
            var mxX = Float.NEGATIVE_INFINITY
            var mnY = Float.POSITIVE_INFINITY
            var mxY = Float.NEGATIVE_INFINITY
            var sx = 0f
            var sy = 0f
            for (i in 0 until n) {
                val f = camZ / (camZ - tz[i])
                val pxVal = cx + tx[i] * scale * f
                val pyVal = cy + ty[i] * scale * f
                slot.px[i] = pxVal
                slot.py[i] = pyVal
                if (pxVal < mnX) mnX = pxVal
                if (pxVal > mxX) mxX = pxVal
                if (pyVal < mnY) mnY = pyVal
                if (pyVal > mxY) mxY = pyVal
                sx += pxVal
                sy += pyVal
            }
            slot.minX = mnX
            slot.maxX = mxX
            slot.minY = mnY
            slot.maxY = mxY
            slot.cx = sx / n
            slot.cy = sy / n
            slot.depth = avgZ + face.bias
            slot.style = face.style
            slot.glowColor = face.glowColor
            slot.strokeColor = face.strokeColor
            slot.strokeWidth = face.strokeWidth * (scale / 115f)
            shadeTriple(face.r, face.g, face.b, face.alpha, nx, ny, nz, face.spec, slot)
            visible.add(slot)
        }

        visible.sortWith(DEPTH_COMPARATOR)

        for (i in visible.indices) {
            val item = visible[i]
            val glow = item.glowColor
            if (item.style == FaceStyle.LED_GLOW && glow != null) {
                val r = max(4f, (item.maxX - item.minX) * 1.45f)
                drawCircle(
                    brush = Brush.radialGradient(
                        colors = listOf(glow.copy(alpha = 0.55f), Color.Transparent),
                        center = Offset(item.cx, item.cy),
                        radius = r,
                    ),
                    radius = r,
                    center = Offset(item.cx, item.cy),
                )
            } else if (glow != null && item.specIntensity > 0.04f) {
                val r = max(item.maxX - item.minX, item.maxY - item.minY) * 0.72f
                if (r > 1f) {
                    drawCircle(
                        brush = Brush.radialGradient(
                            colors = listOf(glow.copy(alpha = (0.14f + item.specIntensity * 0.25f).coerceAtMost(0.32f)), Color.Transparent),
                            center = Offset(item.cx, item.cy),
                            radius = r,
                        ),
                        radius = r,
                        center = Offset(item.cx, item.cy),
                    )
                }
            }

            path.reset()
            path.moveTo(item.px[0], item.py[0])
            for (k in 1 until item.count) {
                path.lineTo(item.px[k], item.py[k])
            }
            path.close()

            if (item.style == FaceStyle.METALLIC_GLOSS && (item.maxX - item.minX) > 2f) {
                drawPath(
                    path,
                    brush = Brush.linearGradient(
                        colors = listOf(item.highlight, item.fill, item.shadow),
                        start = Offset(item.minX, item.minY),
                        end = Offset(item.maxX, item.maxY),
                    ),
                )
            } else {
                drawPath(path, color = item.fill)
            }

            val sc = item.strokeColor
            if (sc != null && item.strokeWidth > 0f) {
                drawPath(path, color = sc, style = Stroke(width = item.strokeWidth, join = StrokeJoin.Round))
            }
        }
    }
}
