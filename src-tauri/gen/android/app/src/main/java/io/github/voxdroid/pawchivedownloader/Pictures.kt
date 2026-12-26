package io.github.voxdroid.pawchivedownloader

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.media.ExifInterface
import android.media.MediaMetadataRetriever
import android.os.Build
import java.io.File
import java.io.IOException
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Small copies of downloaded pictures and videos, made by Android's own
 * decoders. They shrink a picture while they read it, so one of 50 megapixels
 * takes a few megabytes of memory instead of 200: a phone with little of it
 * would otherwise close the app. Blocking: never on the main thread.
 */
object Pictures {
  /** As many pixels as a viewer on a phone has a use for. */
  private const val VIEW_PIXELS = 8_000_000L

  /** A long strip keeps its width up to this many. */
  private const val VIEW_PIXELS_MOST = 24_000_000L
  private const val VIEW_WIDTH = 1080
  private const val VIEWS_KEPT = 24

  /** Where in an archive a video is. */
  class Part(val offset: Long, val length: Long)

  /** A JPEG with `side` pixels on its longest side, written to `dest`. */
  fun thumbnail(src: File, dest: File, side: Int, video: Boolean, part: Part? = null) {
    val large = if (video) frame(src, side, part) else {
      val size = bounds(src)
      var sample = 1
      while (max(size.outWidth, size.outHeight) / (sample * 2) >= side) sample *= 2
      decode(src, sample)
    }
    val scale = min(1f, side.toFloat() / max(large.width, large.height))
    val small = if (scale == 1f) large else Bitmap.createScaledBitmap(
      large,
      max(1, (large.width * scale).roundToInt()),
      max(1, (large.height * scale).roundToInt()),
      true
    )
    if (small !== large) large.recycle()
    save(small, dest, 82, BACKDROP)
  }

  /**
   * A copy no bigger than a phone can show, or null when the picture itself
   * is small enough. Kept in the cache for a while.
   */
  fun view(src: File, cache: File, name: String): File? {
    val size = bounds(src)
    val pixels = size.outWidth.toLong() * size.outHeight
    val narrow = min(size.outWidth, size.outHeight)
    var sample = 1
    while (
      (pixels / (sample.toLong() * sample) > VIEW_PIXELS && narrow / (sample * 2) >= VIEW_WIDTH) ||
      pixels / (sample.toLong() * sample) > VIEW_PIXELS_MOST
    ) sample *= 2
    if (sample == 1) return null
    val dir = File(cache, "view")
    val dest = File(dir, "$name.jpg")
    if (dest.isFile) {
      dest.setLastModified(System.currentTimeMillis())
      return dest
    }
    save(decode(src, sample), dest, 90, Color.BLACK)
    dir.listFiles()?.sortedByDescending { it.lastModified() }?.drop(VIEWS_KEPT)
      ?.forEach { it.delete() }
    return dest
  }

  private fun bounds(src: File): BitmapFactory.Options {
    val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(src.path, size)
    check(size.outWidth > 0 && size.outHeight > 0) { "not a picture" }
    return size
  }

  private fun decode(src: File, sample: Int): Bitmap {
    val how = BitmapFactory.Options().apply { inSampleSize = sample }
    val image = checkNotNull(BitmapFactory.decodeFile(src.path, how)) { "unreadable" }
    // Photos only: of other kinds the reader keeps the whole file in memory.
    val turn = (if (how.outMimeType == "image/jpeg") upright(src) else null) ?: return image
    val turned = Bitmap.createBitmap(image, 0, 0, image.width, image.height, turn, true)
    if (turned !== image) image.recycle()
    return turned
  }

  /** How a camera's picture has to be turned: the decoder leaves it as it lies. */
  private fun upright(src: File): Matrix? {
    val way = try {
      ExifInterface(src.path)
        .getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
    } catch (e: IOException) {
      return null
    }
    val turn = Matrix()
    when (way) {
      ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> turn.setScale(-1f, 1f)
      ExifInterface.ORIENTATION_ROTATE_180 -> turn.setRotate(180f)
      ExifInterface.ORIENTATION_FLIP_VERTICAL -> turn.setScale(1f, -1f)
      ExifInterface.ORIENTATION_TRANSPOSE -> { turn.setRotate(90f); turn.postScale(-1f, 1f) }
      ExifInterface.ORIENTATION_ROTATE_90 -> turn.setRotate(90f)
      ExifInterface.ORIENTATION_TRANSVERSE -> { turn.setRotate(-90f); turn.postScale(-1f, 1f) }
      ExifInterface.ORIENTATION_ROTATE_270 -> turn.setRotate(-90f)
      else -> return null
    }
    return turn
  }

  /** A picture of the video, from its beginning. */
  private fun frame(src: File, side: Int, part: Part?): Bitmap {
    val video = MediaMetadataRetriever()
    try {
      if (part == null) video.setDataSource(src.path)
      else src.inputStream().use { video.setDataSource(it.fd, part.offset, part.length) }
      val sync = MediaMetadataRetriever.OPTION_CLOSEST_SYNC
      val image = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
        video.getScaledFrameAtTime(0, sync, side, side)
      } else {
        video.getFrameAtTime(0, sync)
      }
      return checkNotNull(image) { "no frame" }
    } finally {
      video.release()
    }
  }

  /** Written aside and moved in, so a half-written one is never shown. */
  private fun save(image: Bitmap, dest: File, quality: Int, behind: Int) {
    val solid = if (!image.hasAlpha()) image else {
      val flat = Bitmap.createBitmap(image.width, image.height, Bitmap.Config.ARGB_8888)
      Canvas(flat).apply {
        drawColor(behind)
        drawBitmap(image, 0f, 0f, null)
      }
      image.recycle()
      flat
    }
    dest.parentFile?.mkdirs()
    val part = File(dest.parentFile, ".${dest.name}.${System.nanoTime()}.part")
    try {
      val written = part.outputStream().use {
        solid.compress(Bitmap.CompressFormat.JPEG, quality, it)
      }
      check(written && part.renameTo(dest)) { "cannot write" }
    } finally {
      part.delete()
      solid.recycle()
    }
  }

  /** The app's dark grey, as behind the thumbnails made on a computer. */
  private val BACKDROP = Color.rgb(24, 27, 34)
}
