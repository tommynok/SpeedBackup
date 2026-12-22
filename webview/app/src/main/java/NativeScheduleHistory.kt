package io.github.yawasau.speedbackup.webview

import androidx.compose.foundation.Canvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.kyant.backdrop.Backdrop
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.collect
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.*

private data class ReplayFrame(val time:Long,val lines:List<AnnotatedString>,val progress:JSONObject?)
private data class ReplayPage(val frames:List<ReplayFrame>,val next:Long,val done:Boolean,val status:String)

// Only numeric results survive navigation. The source is an immutable committed recording.
private data class ReplayCounts(val warnings:Int,val errors:Int)
private val replayCounts=android.util.LruCache<String,ReplayCounts>(7)

private class ReplayReader(val api:NativeChrome.HistoryReader,val epoch:String,val id:String,val ink:Color,
                           val anomaliesOnly:Boolean=false,val countOnly:Boolean=false) {
    private var warnings=0
    private var failures=0
    private var logsOnly=anomaliesOnly
    suspend fun counts():ReplayCounts {
        var offset=0L
        do {
            currentCoroutineContext().ensureActive()
            val part=page(offset)
            offset=part.next
        }while(!part.done)
        return ReplayCounts(warnings,failures)
    }
    private val batch=ArrayList<AnnotatedString>()
    private val decoder=NativeLogDecoder({text,runs->
        if(NativeConsolePage.isControl(text))return@NativeLogDecoder
        if(anomaliesOnly){
            when(classifyLogAnomaly(text)){
                0->return@NativeLogDecoder
                1->warnings++
                else->failures++
            }
            if(countOnly)return@NativeLogDecoder
        }
        batch+=buildAnnotatedString {
            if(runs.isEmpty())append(text)
            for(run in runs){
                val base=if(run.color==0L)ink else Color(run.color.toInt())
                val color=if(ink.luminance()<.45f && base.luminance()>.46f)
                    androidx.compose.ui.graphics.lerp(base,Color(0xFF0F172A),.48f) else base
                withStyle(SpanStyle(color=color,fontWeight=FontWeight(run.weight))){append(run.text)}
            }
        }
    },{})
    fun page(offset:Long):ReplayPage{
        fun read(filter:String)=api.get(epoch,"schedule-history-log?id=$id&filter=$filter&offset=$offset&limit=512")
        val body=JSONObject(try{
            read(if(logsOnly)"logs" else "all")
        }catch(e:java.io.IOException){
            // During an upgrade the previous daemon may only know all/errors.
            if(!logsOnly || offset!=0L)throw e
            logsOnly=false
            read("all")
        })
        val events=body.getJSONArray("events")
        val frames=ArrayList<ReplayFrame>()
        val done=body.getBoolean("done")
        val next=body.getLong("next")
        check(done||next>offset)
        for(i in 0 until events.length()){
            val event=events.getJSONObject(i)
            val progress=if(event.getString("type")=="progress")event else null
            if(progress==null)decoder.bytes(event.getString("text").toByteArray())
            if(done&&i==events.length()-1)decoder.bytes(byteArrayOf(),true)
            if(!countOnly && (!anomaliesOnly || batch.isNotEmpty()))
                frames+=ReplayFrame(event.getLong("dtMs"),batch.toList(),progress)
            batch.clear()
        }
        return ReplayPage(frames,next,done,body.optString("status"))
    }
}

@Composable internal fun ScheduleHistory(view:String,data:JSONObject,backdrop:Backdrop,api:NativeChrome.HistoryReader,dispatch:NativeChrome.Action,active:Boolean){
    val ctx=LocalContext.current
    val epoch=data.getString("epoch")
    val material=LocalNativeMaterial.current
    val ui=data.optString("uiStyle","miuix")
    val scale=data.optDouble("scale",1.0).toFloat().coerceIn(.7f,1.5f)
    val card=Color(data.optLong("cardColor",0xff242424L).toInt())
    val ink=if(material)MaterialTheme.colorScheme.onSurface else Color(data.optLong("controlForeground",0xffeeeeeeL).toInt())
    val titleInk=Color(data.optLong("foreground",0xffeeeeeeL).toInt())
    val accent=if(material)MaterialTheme.colorScheme.primary else Color(data.optLong("accentColor",0xff3975f6L).toInt())
    val dark=ink.luminance()>.5f
    fun t(s:String)=NativeLanguage.text(ctx,s)
    @Composable fun style(size:Int,bold:Boolean=false,color:Color=ink)=nativeTextStyle(color=color,fontSize=size.sp,fontWeight=if(bold)FontWeight.SemiBold else FontWeight.Normal,scale=scale)
    @Composable fun chip(label:String,selected:Boolean=false,action:()->Unit){
        val tint=if(selected)accent else ink
        Box(Modifier.clip(RoundedCornerShape(if(material)22.dp else 14.dp))
            .background(tint.copy(alpha=if(selected).17f else .075f))
            .clickable(role=Role.Button,onClick=action).heightIn(min=42.dp).padding(horizontal=12.dp,vertical=6.dp),
            contentAlignment=Alignment.Center){BasicText(t(label),style=style(13,true,tint))}
    }
    val scope=rememberCoroutineScope()
    val list=view=="list"
    val back={dispatch.invoke("back",epoch)}
    val visible by rememberUpdatedState(active)
    var records by remember{mutableStateOf<List<JSONObject>?>(null)}
    val countState=remember(epoch){mutableStateMapOf<String,ReplayCounts?>()}
    var failure by remember{mutableStateOf(false)}
    var copying by remember{mutableStateOf(false)}
    var expanded by remember{mutableStateOf(false)}
    var errors by remember{mutableStateOf(false)}
    var speed by remember{mutableIntStateOf(1)}
    var playing by remember{mutableStateOf(true)}
    var outcome by remember(view){mutableStateOf("")}
    var ended by remember{mutableStateOf(false)}
    var restart by remember{mutableIntStateOf(0)}
    val rows=remember{mutableStateListOf<AnnotatedString>()}
    var progress by remember{mutableStateOf(JSONObject())}
    val scroll=rememberLazyListState()
    LaunchedEffect(view,expanded,errors,restart,ink){
        failure=false
        try{
            if(list){
                records=withContext(Dispatchers.IO){JSONObject(api.get(epoch,"schedule-history")).getJSONArray("records").let{a->List(a.length()){a.getJSONObject(it)}}}
                // Same classifier as the live console. Persist only counts for the
                // immutable recordings in this list, never decoded log data.
                val cache=withContext(Dispatchers.IO){
                    ctx.getSharedPreferences("schedule_counts_v3",android.content.Context.MODE_PRIVATE).all
                }
                val fresh=mutableMapOf<String,Long>()
                for(row in records.orEmpty()){
                    val id=row.getString("id")
                    val key="4/$id/${row.optInt("levelVersion",0)}/${row.optLong("bytes")}/${row.optLong("finishedAt")}"
                    val saved=cache[key] as? Long
                    countState[id]=replayCounts.get(key) ?: saved?.let{ReplayCounts((it ushr 32).toInt(),it.toInt())} ?: try{
                        withContext(Dispatchers.IO){
                            ReplayReader(api,epoch,id,ink,anomaliesOnly=true,countOnly=true).counts()
                        }.also{replayCounts.put(key,it)}
                    }catch(e:CancellationException){throw e}
                    catch(_:Exception){null}
                    countState[id]?.let{fresh[key]=(it.warnings.toLong() shl 32) or it.errors.toLong()}
                }
                if(cache!=fresh)withContext(Dispatchers.IO){
                    val editor=ctx.getSharedPreferences("schedule_counts_v3",android.content.Context.MODE_PRIVATE).edit().clear()
                    for((key,value) in fresh)editor.putLong(key,value)
                    editor.apply()
                }
                return@LaunchedEffect
            }
            rows.clear();ended=false
            outcome=""
            progress=JSONObject()
            val reader=ReplayReader(api,epoch,view,ink,anomaliesOnly=errors)
            var offset=0L
            var prev=0L
            var lastFlush=0L
            val pending=ArrayList<AnnotatedString>()
            var latest:JSONObject?=null
            fun flush(){
                if(pending.isNotEmpty()){rows.addAll(pending);pending.clear()}
                latest?.let{progress=it};latest=null
                lastFlush=android.os.SystemClock.elapsedRealtime()
            }
            do{
                val page=withContext(Dispatchers.IO){reader.page(offset)}
                if(expanded)outcome=page.status
                for(frame in page.frames){
                    if(!expanded){
                        val gap=(frame.time-prev).coerceIn(0,500)
                        if(gap>0 || !playing || !visible){
                            if(!playing || !visible || gap>=16L*speed || android.os.SystemClock.elapsedRealtime()-lastFlush>=16)flush()
                            snapshotFlow{playing&&visible}.first{it}
                            delay(gap/speed)
                            if(!playing || !visible)snapshotFlow{playing&&visible}.first{it}
                        }
                        prev=frame.time
                    }
                    pending.addAll(frame.lines)
                    frame.progress?.let{latest=it}
                }
                flush()
                if(page.done)outcome=page.status
                offset=page.next
            }while(!page.done)
            ended=true
        }catch(e:CancellationException){throw e}
        catch(_:Exception){failure=true}
    }
    LaunchedEffect(expanded,ended,errors){
        if(!expanded || ended)snapshotFlow{rows.size}.collect{if(it>0)scroll.scrollToItem(it-1)}
    }
    Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal=nativeListSideMargin),verticalArrangement=Arrangement.spacedBy(8.dp)){
        Row(verticalAlignment=Alignment.CenterVertically){
            NativeBackButton(t("返回"),titleInk,onClick=back)
            BasicText(t(if(list)"執行紀錄" else "排程終端重播"),style=style(20,true,titleInk))
        }
        if(failure)BasicText(t("無法讀取紀錄，請返回後重試。"),style=style(14,false,titleInk))
        if(list){
            val entries=records
            if(!failure && entries.isNullOrEmpty())BasicText(t(if(entries==null)"讀取中…" else "尚無排程執行紀錄"),style=style(14,false,titleInk))
            LazyColumn(verticalArrangement=Arrangement.spacedBy(10.dp)){
                items(entries?.size?:0){index->
                    val row=entries!![index]
                    val status=row.optString("status")
                    val label=when(status){"success"->"成功";"failed"->"失敗";"partial"->"部分完成";"cancelled"->"已取消";else->"略過"}
                    val tone=when(status){"success"->if(dark)Color(0xFF34D399) else Color(0xFF047857);"failed"->if(dark)Color(0xFFF87171) else Color(0xFFB91C1C);else->if(dark)Color(0xFFFBBF24) else Color(0xFF92400E)}
                    val stamp=SimpleDateFormat("yyyy/MM/dd HH:mm",Locale.getDefault()).format(Date(row.getLong("startedAt")))
                    val duration=android.text.format.DateUtils.formatElapsedTime(row.getLong("durationMs")/1000)
                    NativeComponentCard(ui,card,ink,backdrop=backdrop){
                        Column(Modifier.fillMaxWidth().clickable(role=Role.Button){dispatch.invoke("schedule:replay:"+row.getString("id"),epoch)}.padding(16.dp),verticalArrangement=Arrangement.spacedBy(8.dp)){
                            Row(verticalAlignment=Alignment.CenterVertically){
                                BasicText(stamp,Modifier.weight(1f),style=style(16,true))
                                BasicText(t(label),Modifier.background(tone.copy(alpha=.14f),RoundedCornerShape(50)).padding(horizontal=10.dp,vertical=4.dp),style=style(12,true,tone))
                            }
                            val id=row.getString("id")
                            val counts=countState[id]
                            val issues=when{
                                counts!=null->t("警告 ")+counts.warnings+"  ·  "+t("錯誤 ")+counts.errors
                                countState.containsKey(id)->t("無法讀取紀錄")
                                else->t("讀取中…")
                            }
                            BasicText(t("耗時 ")+duration+"  ·  "+issues,style=style(13))
                            val summary=row.optString("summary")
                            if(summary.isNotBlank() && summary!=label && status!="success")BasicText(io.github.yawasau.speedbackup.notifications.ScheduleText.format(summary, NativeLanguage.get(), ::t),style=style(12))
                            if(row.optBoolean("truncated"))BasicText(t("已省略中間內容"),style=style(12))
                        }
                    }
                }
            }
            return@Column
        }
        val locale=data.optString("uiLanguage",NativeLanguage.get())
        val fixed=remember(progress,outcome,locale){
            NativeConsolePage.replayProgress(progress,outcome).also{NativeCatalog.get(ctx).localize(it,locale)}
        }
        NativeReplayProgress(fixed,data,backdrop,active&&playing&&!ended&&!expanded)
        NativeComponentCard(ui,card,ink,Modifier.weight(1f).fillMaxWidth(),backdrop=backdrop){
            Box(Modifier.fillMaxSize()){
                NativeConsoleAmbientCanvas(LocalConsoleHoliday.current?.let{ConsoleAmbientMode.Holiday(it)}?:ConsoleAmbientMode.ProgressWeather,
                    fixed.optInt("overallPct").toFloat(),dark,LocalWallpaperVisible.current,
                    active&&playing&&!ended&&!expanded&&!data.optBoolean("reducedMotion"),Modifier.matchParentSize())
                Column(Modifier.fillMaxSize().padding(10.dp)){
                    FlowRow(horizontalArrangement=Arrangement.spacedBy(6.dp),verticalArrangement=Arrangement.spacedBy(4.dp)){
                        chip(if(expanded)"動態重播" else "完整展開",expanded){expanded=!expanded;errors=false;playing=true}
                        if(expanded)chip("僅警告／錯誤",errors){errors=!errors}
                        else{
                            chip(if(ended)"重播" else if(playing)"暫停" else "播放"){if(ended){restart++;playing=true}else playing=!playing}
                            chip("$speed×",true){speed=if(speed==64)1 else speed*4}
                        }
                    }
                    if(ended&&rows.isEmpty())BasicText(t(if(errors)"沒有警告或錯誤" else "沒有日誌"),style=style(14))
                    BoxWithConstraints(Modifier.fillMaxSize().padding(horizontal=6.dp)){
                        val density=LocalDensity.current
                        val width=constraints.maxWidth
                        val textSize=14f*scale*LocalContext.current.resources.displayMetrics.scaledDensity
                        LazyColumn(Modifier.fillMaxSize(),state=scroll,contentPadding=PaddingValues(vertical=8.dp),
                            verticalArrangement=Arrangement.spacedBy(4.dp)){
                            items(rows.size){index->
                                val line=rows[index]
                                val layout=remember(line,ink,width,textSize){terminalLayout(line,ink,width,textSize)}
                                Canvas(Modifier.fillMaxWidth().height(with(density){layout.height.toDp()}).semantics{text=line}){
                                    layout.draw(drawContext.canvas.nativeCanvas)
                                }
                            }
                        }
                    }
                }
            }
        }
        Row(Modifier.fillMaxWidth().padding(bottom=8.dp),horizontalArrangement=Arrangement.SpaceEvenly){
            chip("複製日誌",true){
                if(copying)return@chip
                copying=true
                val snapshot=rows.toList()
                scope.launch{
                    val result=runCatching{
                        val clip=withContext(Dispatchers.IO){
                            check(snapshot.isNotEmpty())
                            // Avoid the Binder transaction limit without silently dropping the start.
                            if(snapshot.sumOf{it.length+1}<=200000){
                                android.content.ClipData.newPlainText("SpeedBackup",snapshot.joinToString("\n"){it.text})
                            }else{
                                val dir=java.io.File(ctx.cacheDir,"diagnostic-share/replay")
                                check(dir.isDirectory||dir.mkdirs())
                                // Only keep the latest large copy in this private cache.
                                dir.listFiles()?.filter{it.isFile && it.name.startsWith("schedule-") && it.extension=="txt"}?.forEach{it.delete()}
                                val file=java.io.File.createTempFile("schedule-",".txt",dir)
                                file.bufferedWriter().use{out->snapshot.forEach{out.appendLine(it.text)}}
                                val uri=androidx.core.content.FileProvider.getUriForFile(ctx,ctx.packageName+".diagnostics",file)
                                android.content.ClipData.newUri(ctx.contentResolver,"SpeedBackup",uri)
                            }
                        }
                        val clipboard=requireNotNull(ctx.getSystemService(android.content.ClipboardManager::class.java))
                        clipboard.setPrimaryClip(clip)
                        if(clip.getItemAt(0).uri==null)"已複製日誌" else "日誌較長，已複製完整文字檔"
                    }
                    copying=false
                    if(isActive)android.widget.Toast.makeText(ctx,t(result.getOrDefault("無法複製日誌")),android.widget.Toast.LENGTH_SHORT).show()
                }
            }
            chip("返回",action=back)
        }
    }
}
