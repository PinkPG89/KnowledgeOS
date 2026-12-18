package dev.pinkpg.knowledgeos.galaxy

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import dev.pinkpg.knowledgeos.galaxy.capture.InkCanvasController
import dev.pinkpg.knowledgeos.galaxy.capture.PalmRejectionFilter
import dev.pinkpg.knowledgeos.galaxy.storage.LocalInkRepository
import dev.pinkpg.knowledgeos.galaxy.storage.LocalNoteState
import dev.pinkpg.knowledgeos.galaxy.ui.NoteScreen
import java.io.File

class MainActivity : ComponentActivity() {
    private lateinit var repository: LocalInkRepository
    private lateinit var controller: InkCanvasController
    private val palmFilter = PalmRejectionFilter(stylusOnlyMode = true)
    private var latestTitle: String = "Galaxy 필기 노트"

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        repository = LocalInkRepository(File(filesDir, "ink-notes"))
        val restored: LocalNoteState? = runCatching { repository.loadLatest() }.getOrNull()

        controller = if (restored != null) {
            latestTitle = restored.title
            InkCanvasController(
                documentId = restored.document.id,
                canvas = restored.document.canvas,
            ).apply {
                loadDocument(restored.document)
            }
        } else {
            InkCanvasController()
        }

        setContent {
            MaterialTheme {
                NoteScreen(
                    controller = controller,
                    palmFilter = palmFilter,
                    repository = repository,
                    initialState = restored,
                    onNoteSaved = { saved -> latestTitle = saved.title },
                )
            }
        }
    }

    override fun onPause() {
        super.onPause()
        runCatching {
            repository.saveOffline(
                title = latestTitle,
                document = controller.toDocument(),
            )
        }
    }
}
