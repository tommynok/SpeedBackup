package io.github.yawasau.speedbackup.webview

import android.graphics.RuntimeShader
import android.os.Build
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.spring
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.*
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.sin

// Time is read only while drawing, never by layout. Cancellation freezes the
// accumulated time, so resume does not jump or restart the color cycle.
@Composable internal fun brandTime(playing:Boolean):State<Float> {
    val time=remember{mutableFloatStateOf(0f)}
    LaunchedEffect(playing) {
        if(!playing)return@LaunchedEffect
        val offset=time.floatValue
        val origin=withFrameNanos{it}
        var last=origin
        while(isActive) {
            val now=withFrameNanos{it}
            if(now-last>=16_000_000L){time.floatValue=offset+(now-origin)/1_000_000_000f;last=now}
        }
    }
    return time
}

@Composable internal fun Modifier.brandInk(playing:Boolean,dark:Boolean):Modifier {
    val time=brandTime(playing)
    val colors=remember(dark){if(dark)listOf(Color(0xff7293ff),Color(0xffbd83e8),Color(0xff66c8ee),Color(0xff7293ff))
        else listOf(Color(0xff384cbd),Color(0xff8b3c9b),Color(0xff176c9f),Color(0xff384cbd))}
    return graphicsLayer{compositingStrategy=CompositingStrategy.Offscreen}.drawWithContent {
        drawContent()
        val shift=sin(time.value*.45f)*size.width*.4f
        drawRect(Brush.linearGradient(colors,Offset(-size.width*.4f+shift,0f),Offset(size.width*1.4f+shift,size.height)),blendMode=BlendMode.SrcIn)
    }
}

// HyperOS 3 / compose-miuix-ui OS3_BG_FRAG AGSL shader (same style as KernelSU AboutMiuix).
private const val OS3_BG_FRAG = """
    uniform vec2 uResolution;
    uniform float uAnimTime;
    uniform vec4 uBound;
    uniform float uTranslateY;
    uniform vec3 uPoints[4];
    uniform vec2 uPointsAnim[4];
    uniform vec4 uColors[4];
    uniform float uAlphaMulti;
    uniform float uNoiseScale;
    uniform float uPointRadiusMulti;
    uniform float uSaturateOffset;
    uniform float uLightOffset;

    vec3 rgb2hsv(vec3 c) {
        vec4 K = vec4(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
        vec4 p = mix(vec4(c.bg, K.wz), vec4(c.gb, K.xy), step(c.b, c.g));
        vec4 q = mix(vec4(p.xyw, c.r), vec4(c.r, p.yzx), step(p.x, c.r));
        float d = q.x - min(q.w, q.y);
        float e = 1.0e-10;
        return vec3(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
    }

    vec3 hsv2rgb(vec3 c) {
        vec4 K = vec4(1.0, 2.0 / 3.0, 1.0 / 3.0, 3.0);
        vec3 p = abs(fract(c.xxx + K.xyz) * 6.0 - K.www);
        return c.z * mix(K.xxx, clamp(p - K.xxx, 0.0, 1.0), c.y);
    }

    float hash(vec2 p) {
        vec3 p3 = fract(vec3(p.xyx) * 0.13);
        p3 += dot(p3, p3.yzx + 3.333);
        return fract((p3.x + p3.y) * p3.z);
    }

    float perlin(vec2 x) {
        vec2 i = floor(x);
        vec2 f = fract(x);
        float a = hash(i);
        float b = hash(i + vec2(1.0, 0.0));
        float c = hash(i + vec2(0.0, 1.0));
        float d = hash(i + vec2(1.0, 1.0));
        vec2 u = f * f * (3.0 - 2.0 * f);
        return mix(a, b, u.x) + (c - a) * u.y * (1.0 - u.x) + (d - b) * u.x * u.y;
    }

    float gradientNoise(in vec2 uv) {
        return fract(52.9829189 * fract(dot(uv, vec2(0.06711056, 0.00583715))));
    }

    vec4 main(vec2 fragCoord) {
        vec2 vUv = fragCoord / max(uResolution, vec2(1.0));
        vUv.y = 1.0 - vUv.y;
        vec2 uv = vUv;
        uv -= vec2(0.0, uTranslateY);
        uv.xy -= uBound.xy;
        uv.xy /= max(uBound.zw, vec2(0.0001));

        vec4 color = vec4(0.0);
        float noiseValue = perlin(vUv * uNoiseScale + vec2(-uAnimTime, -uAnimTime));

        for (int i = 0; i < 4; i++) {
            vec4 pointColor = uColors[i];
            pointColor.rgb *= pointColor.a;
            vec2 point = uPointsAnim[i];
            float rad = max(uPoints[i].z * uPointRadiusMulti, 0.0001);
            float d = distance(uv, point);
            float pct = smoothstep(rad, 0.0, d);
            color.rgb = mix(color.rgb, pointColor.rgb, pct);
            color.a = mix(color.a, pointColor.a, pct);
        }

        float oppositeNoise = smoothstep(0.0, 1.0, noiseValue);
        color.rgb /= max(color.a, 0.0001);
        vec3 hsv = rgb2hsv(color.rgb);
        hsv.y = mix(hsv.y, 0.0, oppositeNoise * uSaturateOffset);
        color.rgb = hsv2rgb(hsv);
        color.rgb += oppositeNoise * uLightOffset;

        color.a = clamp(color.a, 0.0, 1.0);
        color.a *= uAlphaMulti;

        color += (10.0 / 255.0) * gradientNoise(fragCoord.xy) - (5.0 / 255.0);
        return vec4(color.rgb * color.a, color.a);
    }
"""

private class Os3Preset(
    val points: FloatArray,
    val colors1: FloatArray,
    val colors2: FloatArray,
    val colors3: FloatArray,
    val colorInterpPeriod: Float,
    val lightOffset: Float,
    val saturateOffset: Float,
    val pointOffset: Float,
)

private val OS3_PHONE_LIGHT = Os3Preset(
    points = floatArrayOf(0.8f, 0.2f, 1.0f, 0.8f, 0.9f, 1.0f, 0.2f, 0.9f, 1.0f, 0.2f, 0.2f, 1.0f),
    colors1 = floatArrayOf(1.0f, 0.9f, 0.94f, 1.0f, 1.0f, 0.84f, 0.89f, 1.0f, 0.97f, 0.73f, 0.82f, 1.0f, 0.64f, 0.65f, 0.98f, 1.0f),
    colors2 = floatArrayOf(0.58f, 0.74f, 1.0f, 1.0f, 1.0f, 0.9f, 0.93f, 1.0f, 0.74f, 0.76f, 1.0f, 1.0f, 0.97f, 0.77f, 0.84f, 1.0f),
    colors3 = floatArrayOf(0.98f, 0.86f, 0.9f, 1.0f, 0.6f, 0.73f, 0.98f, 1.0f, 0.92f, 0.93f, 1.0f, 1.0f, 0.56f, 0.69f, 1.0f, 1.0f),
    colorInterpPeriod = 5.0f,
    lightOffset = 0.1f,
    saturateOffset = 0.2f,
    pointOffset = 0.2f,
)

private val OS3_PHONE_DARK = Os3Preset(
    points = floatArrayOf(0.8f, 0.2f, 1.0f, 0.8f, 0.9f, 1.0f, 0.2f, 0.9f, 1.0f, 0.2f, 0.2f, 1.0f),
    colors1 = floatArrayOf(0.2f, 0.06f, 0.88f, 0.4f, 0.3f, 0.14f, 0.55f, 0.5f, 0.0f, 0.64f, 0.96f, 0.5f, 0.11f, 0.16f, 0.83f, 0.4f),
    colors2 = floatArrayOf(0.07f, 0.15f, 0.79f, 0.5f, 0.62f, 0.21f, 0.67f, 0.5f, 0.06f, 0.25f, 0.84f, 0.5f, 0.0f, 0.2f, 0.78f, 0.5f),
    colors3 = floatArrayOf(0.58f, 0.3f, 0.74f, 0.4f, 0.27f, 0.18f, 0.6f, 0.5f, 0.66f, 0.26f, 0.62f, 0.5f, 0.12f, 0.16f, 0.7f, 0.6f),
    colorInterpPeriod = 8.0f,
    lightOffset = 0.0f,
    saturateOffset = 0.17f,
    pointOffset = 0.4f,
)

private fun os3CycleColors(preset: Os3Preset, index: Int): FloatArray = when (index.mod(4)) {
    1 -> preset.colors1
    3 -> preset.colors3
    else -> preset.colors2
}

@Composable internal fun Modifier.brandAuroraBackground(base:Color, playing:Boolean, dark:Boolean):Modifier {
    val time=brandTime(playing)
    val preset=remember(dark) { if(dark) OS3_PHONE_DARK else OS3_PHONE_LIGHT }
    val colorStage=remember { Animatable(0f) }

    LaunchedEffect(playing, preset) {
        if(!playing) return@LaunchedEffect
        var targetStage=floor(colorStage.value)+1f
        while(isActive) {
            delay((preset.colorInterpPeriod*500f).toLong())
            colorStage.animateTo(
                targetValue = targetStage,
                animationSpec = spring(dampingRatio = 0.9f, stiffness = 35f),
            )
            targetStage+=1f
        }
    }

    if(Build.VERSION.SDK_INT>=Build.VERSION_CODES.TIRAMISU) {
        val shader=remember {
            runCatching {
                RuntimeShader(OS3_BG_FRAG).apply {
                    setFloatUniform("uTranslateY", 0f)
                    setFloatUniform("uNoiseScale", 1.5f)
                    setFloatUniform("uPointRadiusMulti", 1f)
                    setFloatUniform("uAlphaMulti", 1f)
                }
            }.getOrNull()
        }
        if(shader!=null) {
            val brush=remember(shader) { ShaderBrush(shader) }
            val resolution=remember { FloatArray(2) }
            val bound=remember { FloatArray(4) }
            val pointsAnim=remember { FloatArray(8) }
            val colorsBuf=remember { FloatArray(16) }
            return drawBehind {
                drawRect(base)
                val w=size.width.coerceAtLeast(1f)
                val h=size.height.coerceAtLeast(1f)
                resolution[0]=w
                resolution[1]=h
                if(w<=h) {
                    bound[0]=0f; bound[1]=0f; bound[2]=1f; bound[3]=1f
                } else {
                    val aspect=w/h
                    bound[0]=0f; bound[1]=0.5f-aspect*0.5f; bound[2]=1f; bound[3]=aspect
                }
                val t=time.value
                val offset=preset.pointOffset
                for(i in 0 until 4) {
                    val srcX=preset.points[i*3]
                    val srcY=preset.points[i*3+1]
                    val animX=srcX+sin(t+srcY)*offset
                    val animY=srcY+cos(t+animX)*offset
                    pointsAnim[i*2]=animX
                    pointsAnim[i*2+1]=animY
                }
                val stage=colorStage.value
                val baseIdx=floor(stage).toInt()
                val frac=stage-baseIdx
                val cStart=os3CycleColors(preset, baseIdx)
                val cEnd=os3CycleColors(preset, baseIdx+1)
                for(i in 0 until 16) {
                    colorsBuf[i]=cStart[i]+(cEnd[i]-cStart[i])*frac
                }
                shader.setFloatUniform("uResolution", resolution)
                shader.setFloatUniform("uBound", bound)
                shader.setFloatUniform("uAnimTime", t)
                shader.setFloatUniform("uPoints", preset.points)
                shader.setFloatUniform("uPointsAnim", pointsAnim)
                shader.setFloatUniform("uColors", colorsBuf)
                shader.setFloatUniform("uLightOffset", preset.lightOffset)
                shader.setFloatUniform("uSaturateOffset", preset.saturateOffset)
                drawRect(brush)
            }
        }
    }

    // Android 9-12 fallback using the exact same KSU/OS3 palette
    return drawBehind {
        drawRect(base)
        val t=time.value*0.4f
        val w=size.width.coerceAtLeast(1f)
        val h=size.height.coerceAtLeast(1f)
        val r=minOf(w,h)*0.75f
        val alpha=if(dark) 0.34f else 0.45f
        val c1=Offset(w*(0.24f+0.15f*sin(t)), h*(0.22f+0.08f*cos(t*0.8f)))
        val c2=Offset(w*(0.76f+0.15f*cos(t*0.85f)), h*(0.26f+0.09f*sin(t*0.7f)))
        val c3=Offset(w*(0.48f+0.18f*sin(t*0.7f+2f)), h*(0.55f+0.10f*cos(t*0.9f)))
        drawRect(Brush.radialGradient(listOf((if(dark) Color(0xff330fe0) else Color(0xffffe5f0)).copy(alpha=alpha), Color.Transparent), c1, r))
        drawRect(Brush.radialGradient(listOf((if(dark) Color(0xff00a3f5) else Color(0xff94bdff)).copy(alpha=alpha), Color.Transparent), c2, r))
        drawRect(Brush.radialGradient(listOf((if(dark) Color(0xff944cbd) else Color(0xffbdbfff)).copy(alpha=alpha*0.85f), Color.Transparent), c3, r))
    }
}
