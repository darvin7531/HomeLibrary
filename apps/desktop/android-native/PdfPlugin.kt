package ru.vernoda.homelibrary.nativepdf

import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.pdf.PdfRenderer
import android.os.ParcelFileDescriptor
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.roundToInt

@InvokeArg
class PdfArgs {
    lateinit var path: String
    var page: Int = 0
}

// Called only by the Rust PDF adapter with an already verified local CAS path.
// This plugin has no frontend permission or registered JavaScript command.
@TauriPlugin
class PdfPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val MAX_PAGES = 10000
        private const val EDGE = 1600
        private const val MAX_PNG = 12 * 1024 * 1024
        private val worker = Executors.newSingleThreadExecutor()
    }

    private fun submit(invoke: Invoke, action: () -> JSObject) {
        worker.execute {
            try { invoke.resolve(action()) }
            catch (_: Exception) { invoke.reject("PDF unavailable, invalid, encrypted or outside supported limits") }
        }
    }

    private fun <T> withPdf(path: String, action: (PdfRenderer) -> T): T {
        val root = File(activity.applicationInfo.dataDir).canonicalFile
        val file = File(path).canonicalFile
        require(file.path.startsWith(root.path + File.separator) && file.isFile)
        val fd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
        val renderer = try { PdfRenderer(fd) } catch (e: Exception) {
            fd.close()
            throw e
        }
        // PdfRenderer owns the descriptor after successful construction.
        return renderer.use {
            require(it.pageCount in 1..MAX_PAGES)
            action(it)
        }
    }

    @Command
    fun pageCount(invoke: Invoke) {
        submit(invoke) {
            val args = invoke.parseArgs(PdfArgs::class.java)
            withPdf(args.path) { renderer ->
                JSObject().apply { put("pages", renderer.pageCount) }
            }
        }
    }

    @Command
    fun renderPage(invoke: Invoke) {
        submit(invoke) {
            val args = invoke.parseArgs(PdfArgs::class.java)
            withPdf(args.path) { renderer ->
                require(args.page in 1..renderer.pageCount)
                renderer.openPage(args.page - 1).use { page ->
                    require(page.width > 0 && page.height > 0)
                    val scale = EDGE.toDouble() / max(page.width, page.height)
                    val width = (page.width * scale).roundToInt().coerceIn(1, EDGE)
                    val height = (page.height * scale).roundToInt().coerceIn(1, EDGE)
                    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                    try {
                        bitmap.eraseColor(Color.WHITE)
                        page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                        val bytes = ByteArrayOutputStream()
                        require(bitmap.compress(Bitmap.CompressFormat.PNG, 100, bytes))
                        require(bytes.size() in 1..MAX_PNG)
                        JSObject().apply {
                            put("png", Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP))
                        }
                    } finally { bitmap.recycle() }
                }
            }
        }
    }
}
