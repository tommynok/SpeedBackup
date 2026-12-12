package io.github.yawasau.speedbackup.webview

import android.content.Context
import com.xayah.dex.CCHelper
import org.json.JSONObject

/** Offline Russian translation catalog loaded lazily from assets/i18n/ru.json. */
internal class NativeRussianTranslator(context: Context) {
    private data class PatternRule(val regex: Regex, val replacement: String)

    private val exact: Map<String, String>
    private val patterns: List<PatternRule>
    private val phrases: List<Pair<String, String>>

    init {
        val root = context.assets.open("i18n/ru.json").bufferedReader().use { JSONObject(it.readText()) }
        val exactObj = root.optJSONObject("exact") ?: JSONObject()
        val exactMap = HashMap<String, String>(exactObj.length() * 2)
        for (key in exactObj.keys()) {
            exactMap[key] = exactObj.getString(key)
        }
        exact = exactMap

        val patArr = root.optJSONArray("patterns")
        val patList = ArrayList<PatternRule>(patArr?.length() ?: 0)
        if (patArr != null) {
            for (i in 0 until patArr.length()) {
                val pair = patArr.optJSONArray(i) ?: continue
                if (pair.length() >= 2) {
                    val expr = pair.optString(0)
                    val repl = pair.optString(1)
                    if (expr.isNotEmpty()) {
                        patList.add(PatternRule(Regex(expr), repl))
                    }
                }
            }
        }
        patterns = patList

        val phrArr = root.optJSONArray("phrases")
        val phrList = ArrayList<Pair<String, String>>(phrArr?.length() ?: 0)
        if (phrArr != null) {
            for (i in 0 until phrArr.length()) {
                val pair = phrArr.optJSONArray(i) ?: continue
                if (pair.length() >= 2) {
                    val src = pair.optString(0)
                    val dst = pair.optString(1)
                    if (src.isNotEmpty()) phrList.add(src to dst)
                }
            }
        }
        phrases = phrList
    }

    fun hasCjk(value: String): Boolean = value.any {
        it in '\u3400'..'\u9fff' || it in '\uf900'..'\ufaff'
    }

    private fun applyReplacement(template: String, match: MatchResult, cc: CCHelper, depth: Int): String {
        val sb = StringBuilder(template.length + 16)
        var i = 0
        while (i < template.length) {
            val ch = template[i]
            if (ch == '$' && i + 1 < template.length && template[i + 1].isDigit()) {
                var j = i + 1
                while (j < template.length && template[j].isDigit()) j++
                val idx = template.substring(i + 1, j).toIntOrNull()
                if (idx != null && idx < match.groupValues.size) {
                    var arg = match.groupValues[idx]
                    if (depth < 2 && arg.isNotEmpty() && !arg.startsWith("/") && hasCjk(arg)) {
                        arg = translateLine(arg, cc, false, depth + 1)
                    }
                    sb.append(arg)
                }
                i = j
            } else {
                sb.append(ch)
                i++
            }
        }
        return sb.toString()
    }

    private fun isWordChar(c: Char): Boolean = c.isLetterOrDigit() && c.code < 0x3400

    private fun replaceWithSpacing(text: String, src: String, dst: String): String {
        var idx = text.indexOf(src)
        if (idx < 0) return text
        val sb = StringBuilder(text.length + 32)
        var cursor = 0
        val dstStartsWord = dst.isNotEmpty() && isWordChar(dst.first())
        val dstEndsWord = dst.isNotEmpty() && isWordChar(dst.last())
        while (idx >= 0) {
            sb.append(text, cursor, idx)
            if (dstStartsWord && sb.isNotEmpty() && isWordChar(sb[sb.length - 1])) {
                sb.append(' ')
            }
            sb.append(dst)
            val after = idx + src.length
            if (dstEndsWord && after < text.length && isWordChar(text[after])) {
                sb.append(' ')
            }
            cursor = after
            idx = text.indexOf(src, cursor)
        }
        sb.append(text, cursor, text.length)
        return sb.toString()
    }

    private fun applyPhrases(input: String, cc: CCHelper): String {
        if (!hasCjk(input)) return input
        var out = cc.s2t(input)
        for ((src, dst) in phrases) {
            if (out.contains(src)) {
                out = replaceWithSpacing(out, src, dst)
                if (!hasCjk(out)) break
            }
        }
        return out
            .replace('：', ':')
            .replace('，', ',')
            .replace('；', ';')
            .replace('（', '(')
            .replace('）', ')')
            .replace('、', ',')
            .replace(Regex(" {2,}"), " ")
            .trim()
    }

    private fun translateLine(line: String, cc: CCHelper, isLog: Boolean, depth: Int): String {
        if (line.isEmpty()) return line
        exact[line]?.let { return it }
        if (!hasCjk(line)) return line

        var start = 0
        while (start < line.length && line[start].isWhitespace()) start++
        var end = line.length
        while (end > start && line[end - 1].isWhitespace()) end--
        if (start >= end) return line

        val leading = if (start > 0) line.substring(0, start) else ""
        val trailing = if (end < line.length) line.substring(end) else ""
        val core = line.substring(start, end)

        exact[core]?.let { return leading + it + trailing }

        val trad = cc.s2t(core)
        if (trad != core) {
            exact[trad]?.let { return leading + it + trailing }
        }

        for (rule in patterns) {
            val m = rule.regex.matchEntire(core) ?: (if (trad != core) rule.regex.matchEntire(trad) else null)
            if (m != null) {
                return leading + applyReplacement(rule.replacement, m, cc, depth) + trailing
            }
        }

        val phrased = applyPhrases(core, cc)
        return if (phrased != core || !isLog) leading + phrased + trailing else line
    }

    fun translate(value: String, cc: CCHelper, isLog: Boolean = false): String {
        if (value.isEmpty()) return value
        exact[value]?.let { return it }
        if (!hasCjk(value)) return value
        if (value.indexOf('\n') < 0) {
            return translateLine(value, cc, isLog, 0)
        }
        val trimmed = value.trim()
        if (trimmed.isNotEmpty()) {
            exact[trimmed]?.let { return it }
            val trad = cc.s2t(trimmed)
            if (trad != trimmed) {
                exact[trad]?.let { return it }
            }
            for (rule in patterns) {
                val m = rule.regex.matchEntire(trimmed)
                    ?: (if (trad != trimmed) rule.regex.matchEntire(trad) else null)
                if (m != null) {
                    return applyReplacement(rule.replacement, m, cc, 0)
                }
            }
        }
        val lines = value.split('\n')
        val out = StringBuilder(value.length * 2)
        for (idx in lines.indices) {
            if (idx > 0) out.append('\n')
            out.append(translateLine(lines[idx], cc, isLog, 0))
        }
        return out.toString()
    }
}
