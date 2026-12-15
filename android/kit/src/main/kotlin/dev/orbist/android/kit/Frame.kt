package dev.orbist.android.kit

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

data class Frame(val type: String, val body: JsonElement?) {
    companion object {
        fun read(element: JsonElement): Frame {
            val fields = element.jsonObject
            return Frame(fields.getValue("type").jsonPrimitive.content, fields["body"])
        }
    }
}
