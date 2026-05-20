// deepgram-live: capture system audio output via ScreenCaptureKit and stream
// it to Deepgram's WebSocket API for real-time transcription. Unlike Groq
// (chunked HTTP), Deepgram emits interim word-by-word transcripts as you
// speak — that's the whole point of using it.
//
// Permission required: Screen Recording (TCC). macOS prompts on first run.
// Required env var: DEEPGRAM_API_KEY (https://console.deepgram.com — $200 free).

import Foundation
import ScreenCaptureKit
import AVFoundation
import CoreMedia
import CoreGraphics

// Force line-buffered output so transcripts appear in /tmp/deepgram-live.log
// as soon as they're printed.
setvbuf(stdout, nil, _IOLBF, 0)
setvbuf(stderr, nil, _IOLBF, 0)

// Emit a machine-readable JSON Lines event on stdout. Each call writes a single
// JSON object followed by `\n` — designed for the parent Tauri process to parse.
func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj),
          let s = String(data: data, encoding: .utf8) else { return }
    print(s)
}

// MARK: - Config

let sampleRate: Int = 16000
let language: String = {
    let args = CommandLine.arguments
    if let idx = args.firstIndex(of: "--language"), idx + 1 < args.count {
        return args[idx + 1]
    }
    return "multi"
}()
let model: String = "nova-3"         // current Deepgram flagship, multi-language

// Client-side voice activity detection. Audio below this peak is treated as
// silence and NOT sent to Deepgram. Trade-off: lower threshold = more audio
// sent (slightly higher Deepgram billing) but tighter capture of quiet
// onsets/tails. Hangover keeps sending after voice ends so trailing phonemes
// aren't clipped — but must be kept short (~500ms) because while audio is
// flowing, Deepgram's `endpointing` clock can't fire to finalize. With these
// tighter values the perceived "speaker stopped → question on screen" lag
// drops from ~1.7s to ~300-500ms.
let vadPeakThreshold: Float = 0.005   // -46 dBFS — capture quieter speech
let hangoverBuffers: Int = 5          // SCK ~100ms buffers → ~500ms tail

// Keepalive cadence. Deepgram closes idle WS after ~10s without data. If our
// VAD is gating everything as silence, push `{"type":"KeepAlive"}` to keep the
// session warm without sending audio.
let keepAliveInterval: TimeInterval = 5.0

let dgKey: String = {
    guard let v = ProcessInfo.processInfo.environment["DEEPGRAM_API_KEY"], !v.isEmpty else {
        fputs("ERROR: DEEPGRAM_API_KEY environment variable is not set.\n", stderr)
        fputs("Sign up at https://console.deepgram.com (free $200, no card) and export DEEPGRAM_API_KEY=...\n", stderr)
        exit(2)
    }
    return v
}()

// MARK: - Question extraction
//
// Mirrors deepgram-live-win/src/questions.rs. Two modes:
//   STRICT — applied to interim transcripts. Emits ONLY sentences ending
//   in `?`. Avoids spamming partial heuristic matches from a growing
//   transcript ("tell me", "tell me about", "tell me about your", ...).
//
//   LOOSE — applied to final transcripts. Same `?` detection PLUS a wide
//   heuristic that catches interrogative-intent statements: WH-pronoun
//   starters, subject-aux inversion (yes/no questions), indirect-question
//   phrases ("tell me", "could you describe"), and interview-specific
//   prompts ("your experience with"). Coverage: English, neutral Spanish,
//   and Argentine / Río Platense Spanish (voseo: contame, decime, podés).
//
// False positives are a feature here — better to surface a non-question
// than miss a real one in the middle of a meeting.

// WH-pronouns / open-question starters — English
let WH_EN: [String] = [
    // Bare WH
    "how", "what", "why", "where", "when", "who", "whom", "whose", "which",
    // WH + measure
    "how much", "how many", "how long", "how often", "how come",
    "how soon", "how far", "how big", "how small", "how fast",
    "how well", "how easy", "how hard", "how difficult",
    // WH + qualifier
    "what about", "what if", "what kind", "what type", "what sort",
    "what makes", "what made", "what causes", "what caused",
    "what brings", "what brought", "what drove",
    // WH + verb
    "how do", "how does", "how did", "how would", "how could", "how should",
    "how can", "how will", "how have", "how has", "how is", "how are",
    "what would", "what could", "what should", "what will", "what does",
    "what is", "what was", "what were",
    "why do", "why does", "why did", "why would", "why should", "why is",
    "why not", "why are",
    "when do", "when does", "when did", "when will", "when would",
    "when can", "when should", "when is",
    "where do", "where does", "where did", "where will", "where is", "where are",
    "who is", "who was", "who would", "who can", "who will", "who has",
    // Compound prepositional
    "by what", "in what", "to what", "for what", "with what", "from what",
    "by how", "in how",
    "to whom", "for whom",
    "in which", "of which", "from which",
    // Open-ended starters
    "how about", "how's", "what's",
    "how was", "how were",
]

// WH-pronouns — Spanish (neutral / peninsular)
let WH_ES: [String] = [
    "qué", "cómo", "por qué", "para qué", "dónde", "adónde",
    "cuándo", "cuál", "cuáles", "cuánto", "cuántos", "cuántas", "cuánta",
    "quién", "quiénes",
    "de dónde", "a dónde", "en qué", "a qué", "con qué", "de qué",
    "sin qué", "sobre qué", "tras qué",
    "para quién", "por quién", "con quién", "de quién", "sin quién",
    "por dónde", "hasta dónde", "desde dónde",
    "hasta cuándo", "desde cuándo", "hace cuánto",
    "qué es", "qué hay", "qué tiene", "qué tienes", "qué tienen",
    "qué pasa", "qué pasó", "qué pasará", "qué sucede", "qué sucedió",
    "qué hace", "qué haces", "qué hacen", "qué hizo",
    "cómo es", "cómo se", "cómo está", "cómo están", "cómo van", "cómo voy",
    "cómo hace", "cómo haces", "cómo hizo", "cómo lo hace",
    "por qué no", "por qué sí", "por qué es", "por qué hay",
    "cuándo es", "cuándo va", "cuándo fue", "para cuándo",
    "dónde es", "dónde está", "dónde están", "dónde queda",
    "cuál es", "cuáles son", "cuál fue", "cuál sería",
    "qué tan", "qué tanto", "qué tal", "qué tal te",
    "cómo te", "cómo le",
]

// WH — Argentinian / Río Platense voseo compounds
let WH_ES_AR: [String] = [
    "qué onda", "qué onda con", "qué pinta", "qué pinta tiene",
    "qué cara", "qué tal te", "qué tal con",
    "qué hacés", "qué hacías", "qué hiciste",
    "qué decís", "qué dicen", "qué dijiste",
    "qué pensás", "qué pensás vos", "qué pensás de",
    "qué te parece", "qué te parece si", "qué les parece",
    "cómo te va", "cómo te fue", "cómo te va con",
    "cómo lo ves", "cómo viene", "cómo vas con",
    "cómo te llevás", "cómo te llevás con",
    "y vos qué", "y vos cómo", "y vos cuándo", "y vos dónde",
    "y vos por qué", "y vos si", "y vos qué pensás",
    "che qué", "che cómo", "che dónde", "che cuándo", "che por qué",
    "y entonces qué", "y ahora qué",
]

// Subject-Aux inversion (yes/no questions, English)
let AUX_EN: [String] = [
    "do you", "do i", "do we", "do they", "do these", "do those",
    "does he", "does she", "does it", "does that", "does this", "does anyone",
    "did you", "did he", "did she", "did it", "did they", "did we",
    "am i", "am i supposed",
    "are you", "are we", "are they", "are these", "are those", "are there",
    "is he", "is she", "is it", "is this", "is that", "is there",
    "was he", "was she", "was it", "was that", "was this", "was there",
    "were you", "were we", "were they", "were these", "were those",
    "will you", "will he", "will she", "will it", "will they", "will we", "will there",
    "would you", "would he", "would she", "would they", "would we", "would it",
    "can you", "can he", "can she", "can it", "can we", "can they",
    "could you", "could he", "could she", "could we", "could they", "could it",
    "should i", "should you", "should we", "should they", "should he", "should she",
    "shall we", "shall i",
    "may i", "may we", "might you", "might we", "might they",
    "must you", "must we", "must i",
    "have you", "have we", "have they", "have i",
    "has he", "has she", "has it", "has anyone", "has there",
    "had you", "had he", "had she", "had they",
    // "is it ___"
    "is it true", "is it possible", "is it correct", "is it right",
    "is it normal", "is it common", "is it safe", "is it ok",
    "is it okay", "is it fine", "is it worth", "is it really",
    "is it actually", "is it always", "is it ever",
    "is there any", "is there a", "is there anything", "is there anyone",
    "is anyone", "is anybody", "is everyone",
    "are there any", "are you sure", "are you aware",
    "are you able", "are you familiar", "are you ready", "are you ok",
    "are you okay", "are you saying", "are you suggesting",
    // Negative contractions
    "isn't it", "isn't there", "isn't he", "isn't she", "isn't that",
    "isn't this",
    "aren't you", "aren't we", "aren't they", "aren't there", "aren't those",
    "wasn't it", "wasn't he", "wasn't she", "wasn't that", "wasn't there",
    "weren't you", "weren't they", "weren't we",
    "doesn't it", "doesn't he", "doesn't she", "doesn't that",
    "don't you", "don't we", "don't they", "don't i",
    "didn't you", "didn't he", "didn't she", "didn't they", "didn't we",
    "hasn't he", "hasn't she", "hasn't it", "hasn't anyone",
    "haven't you", "haven't we", "haven't they", "haven't i",
    "hadn't you", "hadn't he", "hadn't she", "hadn't they",
    "won't you", "won't they", "won't we", "won't it", "won't he",
    "wouldn't you", "wouldn't it", "wouldn't they", "wouldn't we",
    "couldn't you", "couldn't we", "couldn't they", "couldn't it",
    "shouldn't you", "shouldn't we", "shouldn't they", "shouldn't it",
    "can't you", "can't we", "can't they", "can't it",
    "might it", "might that", "might this",
    "must it", "must that",
    "ought you", "ought we", "ought i",
    "dare you", "dare i",
]

// Subject-Aux — Spanish neutral
let AUX_ES: [String] = [
    "es cierto", "es cierto que", "es verdad", "es verdad que",
    "es correcto", "es correcto que", "es posible", "es posible que",
    "es común", "es normal", "es seguro", "es necesario", "es importante",
    "es bueno", "es malo", "es mejor", "es peor", "es válido",
    "es real", "es factible", "es viable", "es razonable",
    "está bien", "está mal", "está claro", "está confirmado",
    "está permitido", "está disponible", "está listo",
    "hay alguna", "hay alguno", "hay algún", "hay algo",
    "hay alguien", "hay alguna forma", "hay alguna manera",
    "hay forma de", "hay manera de", "hay diferencia",
    "hay problema", "hay riesgo", "hay límite",
    "puede ser", "puede ser que", "puede hacerse", "puede hacer",
    "puede uno", "puede explicar", "puedes explicar",
    "pueden explicar", "pueden ustedes",
    "tiene sentido", "tiene alguna", "tiene algún", "tienes algún",
    "tienes alguna", "tienes algo", "tienen algún", "tienen alguna",
    "tienen algo", "tiene experiencia", "tienes experiencia",
    "existe alguna", "existe algún", "existe algo", "existe forma",
    "existe manera", "existen", "existen casos",
    "sabe usted", "sabes si", "sabes algo", "saben si", "saben algo",
    "sabes cómo", "saben cómo",
    "ha probado", "ha intentado", "han probado", "han intentado",
    "ha visto", "han visto", "ha considerado", "han considerado",
    "se puede", "se podría", "se debería", "se debe",
    "se hace", "se logra",
    "podemos", "podríamos", "podrías", "podría usted",
    "será", "será que", "sería", "sería bueno", "sería posible",
    "fue", "fuiste", "fueron",
    "estarías", "estarías dispuesto", "estarían dispuestos",
]

// Subject-Aux — Río Platense voseo
let AUX_ES_AR: [String] = [
    "tenés algo", "tenés alguna", "tenés algún", "tenés idea",
    "tenés ganas", "tenés experiencia", "tenés ejemplo",
    "tenés algún ejemplo", "tenés algún caso", "tenés tiempo",
    "sabés algo", "sabés alguna", "sabés cómo", "sabés cuándo",
    "sabés dónde", "sabés si", "sabés qué", "sabés por qué",
    "podés", "podés contarme", "podés decirme", "podés explicarme",
    "podés mostrarme", "podés mencionarme", "podés citar",
    "podés darme", "podés indicarme", "podés compartirme",
    "viste", "viste cuando", "viste cómo", "viste algo",
    "viste alguna vez", "viste si", "viste qué",
    "querés", "querés contarme", "querés explicarme",
    "querés decirme", "querés que",
    "te animás", "te animás a", "te animaste",
    "te animaste a", "te animarías",
    "te suena", "te acordás", "te acordás de", "te acordás cuando",
    "te pasó", "te pasó alguna vez",
    "che", "che sabés", "che tenés", "che viste",
    "che decime", "che contame", "che explicame",
    "ves alguna", "ves algo", "ves cómo",
    "estarías dispuesto", "estarías de acuerdo",
    "hay onda", "hay drama", "hay quilombo",
    "alguna vez", "alguna vez te", "alguna vez pasó",
]

// Indirect questions — English
let INDIRECT_EN: [String] = [
    "tell me", "tell us", "tell them", "tell everyone",
    "explain", "describe", "walk me through", "walk us through",
    "i'd like to know", "i would like to know", "i want to know",
    "i want to understand",
    "i'm curious about", "i am curious about", "i'm wondering", "i was wondering",
    "could you explain", "could you describe", "could you elaborate",
    "could you walk", "could you tell", "could you share",
    "can you explain", "can you describe", "can you elaborate",
    "can you walk", "can you share", "can you tell",
    "would you mind", "would you be willing",
    "share your", "share with me", "share with us",
    "let me know", "let's discuss", "let us discuss",
    "help me understand", "help us understand",
    "give me an example", "give us an example", "give me an idea",
    "what's your take on", "what's your opinion", "what's your view",
    "what do you think", "what do you feel",
    "how do you feel", "how do you handle", "how do you manage", "how do you approach",
    "how would you", "what would you",
    "talk to me about", "talk to us about", "talk about",
    "elaborate on", "elaborate about", "expand on", "go deeper into", "go into",
    "i'd love to hear", "we'd love to hear",
    "i'd love to understand", "we'd love to understand",
    "your experience with", "your background in", "your approach to",
    "your strengths", "your weaknesses", "your process", "your perspective on",
    "describe a time", "describe a situation", "describe an instance",
    "describe an example",
    "tell me a time", "tell me about a time",
    "give me a sense",
    "biggest challenge", "proudest accomplishment", "proudest moment",
    "let's talk about", "speak to",
    // could/can you ___ extended
    "could you mention", "could you mention me", "could you list",
    "could you cite", "could you show", "could you give",
    "could you indicate", "could you point", "could you point out",
    "could you name", "could you outline", "could you summarize",
    "could you clarify", "could you confirm", "could you specify",
    "could you provide", "could you help",
    "can you mention", "can you list", "can you cite", "can you show",
    "can you give", "can you indicate", "can you point",
    "can you name", "can you outline", "can you summarize",
    "can you clarify", "can you confirm", "can you specify",
    "can you provide", "can you help",
    // Imperatives
    "give me", "give us", "show me", "show us",
    "list", "name a", "name one", "name some", "name the",
    "mention", "mention a", "mention one", "mention some",
    "outline", "summarize", "clarify", "specify",
    "provide an example", "provide examples", "provide a",
    "point me to", "point us to",
    "guide me through", "guide us through",
    "run me through", "run us through",
    "go through",
    "let me ask", "let us know", "let me get",
    // Opinion / interview
    "in your opinion", "in your view", "in your experience",
    "from your perspective", "from your point of view",
    "any chance", "any thoughts", "any thoughts on",
    "any ideas", "any ideas on", "any tips", "any advice",
    "any suggestions", "any insights", "any examples",
    "have you ever", "have you tried", "have you considered",
    "have you seen", "have you heard", "have you worked",
    "have you used",
    "what makes you", "what made you", "what drives you",
    "what motivates you", "what excites you",
    "i have a question", "i've got a question", "quick question",
    "one question", "a question for you", "a quick question",
    "would you say", "would you agree", "would you consider",
    "would you describe", "would you mind sharing",
    "do you think", "do you feel", "do you believe",
    "do you agree", "do you remember", "do you recall",
    "do you have", "do you know", "do you mind",
    "any reason", "any particular reason",
    "the reason being", "the question is",
    "i'm asking because", "the thing is",
    "would you mention", "would you list", "would you share",
    "would you cite", "would you show", "would you give",
    "please mention", "please tell", "please share",
    "please describe", "please explain", "please list",
    "please give", "please show", "please clarify",
    "please confirm", "please specify",
    "if you could mention", "if you could tell",
    "if you could share", "if you could explain",
    "if you could describe", "if you could give",
    "if you could list", "if you could clarify",
    "i'd like you to mention", "i'd like you to tell",
    "i'd like you to share", "i'd like you to explain",
    "i'd like you to describe",
    "i would like you to", "i'd want you to",
    "here's a question", "here's another", "here's one",
    "here's another question", "here's another thing",
    "here's a thought", "here's a quick one",
    "i'm wondering if", "i was wondering if",
    "i was just thinking", "i've been wondering",
    "i've been meaning to ask", "i meant to ask",
    "i wanted to ask", "i want to ask",
    "something i wanted to ask", "something i've been wondering",
    "out of curiosity", "just curious",
    "random question", "random thought",
    "quick one", "quickly",
    "so tell me", "so explain", "so describe",
    "okay so", "ok so", "alright so",
    "before we go", "before we wrap",
    "before we move on", "before we continue",
    "last question", "final question", "one final",
    "one last", "one more",
    "regarding", "with regards to", "with regard to",
    "as for", "as to", "about your", "about the",
    "to mention", "to share", "to describe",
    "to explain", "to tell us", "to tell me",
]

// Indirect questions — Spanish (neutral / peninsular)
let INDIRECT_ES: [String] = [
    "cuéntame", "cuéntanos", "cuéntales", "cuente", "cuenten",
    "explícame", "explícanos", "explícale", "explique", "expliquen",
    "descríbeme", "descríbenos", "describe", "describan",
    "háblame de", "háblanos de", "habla de", "hablen de",
    "habla sobre", "habla acerca",
    "comparte tu", "comparte tus", "comparte conmigo", "comparte con nosotros",
    "me gustaría saber", "nos gustaría saber",
    "me gustaría entender", "nos gustaría entender",
    "quisiera saber", "quiero saber", "quiero entender", "quisiera entender",
    "podrías decirme", "podría decirme",
    "me podrías decir", "me podría decir",
    "podrías explicar", "podría explicar",
    "me podrías explicar", "me podría explicar",
    "podrías contar", "me podrías contar", "podría contar",
    "podrías compartir", "me podrías compartir",
    "déjame saber", "déjenme saber",
    "dame un ejemplo", "danos un ejemplo", "denme un ejemplo",
    "qué piensas", "qué piensa", "qué piensan",
    "qué opinas", "qué opina", "qué opinan",
    "cómo manejarías", "cómo manejas", "cómo manejaría",
    "qué harías", "qué haría", "qué harían",
    "tu experiencia con", "su experiencia con",
    "tu enfoque", "tu proceso", "tus fortalezas", "tus debilidades",
    "tu mayor desafío", "tu mayor logro", "logro más grande",
    "describe una vez", "describe una situación",
    "cuenta una vez", "cuenta una situación",
    "platícame", "platícanos", "platícale",
    // podrías ___ verbos extendidos
    "podrías mencionar", "podrías mencionarme", "podrías mencionarnos",
    "podrías citar", "podrías citarme", "podrías mostrar",
    "podrías mostrarme", "podrías indicar", "podrías indicarme",
    "podrías nombrar", "podrías nombrarme", "podrías enumerar",
    "podrías listar", "podrías describirme", "podrías describirnos",
    "podrías dar", "podrías darme", "podrías darnos",
    "podrías ayudarme", "podrías ayudarnos", "podrías aclarar",
    "podrías aclararme", "podrías confirmar", "podrías confirmarme",
    "podrías especificar", "podrías profundizar", "podrías resumir",
    "podrías ampliar", "podrías detallar", "podrías comentar",
    "podrías ponerme", "podrías ponernos", "podrías recomendarme",
    "podría mencionar", "podría mencionarme", "podría citar",
    "podría mostrarme", "podría indicarme", "podría darme",
    "podría explicarme", "podría confirmarme", "podría aclararme",
    "podría ayudarme", "podría detallarme",
    "me podrías mencionar", "me podrías citar", "me podrías mostrar",
    "me podrías indicar", "me podrías dar", "me podrías nombrar",
    "me podrías enumerar", "me podrías listar", "me podrías describir",
    "me podría mencionar", "me podría citar", "me podría mostrar",
    "me podría indicar", "me podría dar", "me podría nombrar",
    "dime", "dinos", "dile", "dame", "danos",
    "muéstrame", "muéstranos", "indícame", "indícanos",
    "menciona", "menciónanos", "menciónenos", "menciónenme",
    "menciónenle", "menciónenles",
    "cita", "citemos", "nombra", "enumera", "lista",
    "detalla", "detállanos", "detállame", "amplía",
    "aclárame", "aclárenos", "confirma", "confírmame",
    "resume", "resúmenos", "resúmeme",
    "ayúdame", "ayúdanos", "ayúdenme", "ayúdennos",
    "en tu opinión", "en su opinión", "según tú", "según usted",
    "desde tu punto de vista", "desde su punto de vista",
    "desde tu perspectiva", "desde su perspectiva",
    "a tu parecer", "a su parecer",
    "tu opinión sobre", "su opinión sobre",
    "alguna idea", "alguna sugerencia", "algún consejo",
    "algún ejemplo", "algún caso", "alguna experiencia",
    "alguna vez has", "alguna vez ha",
    "has considerado", "ha considerado", "han considerado",
    "has probado", "ha probado", "han probado",
    "has visto", "ha visto", "han visto",
    "has trabajado con", "ha trabajado con", "han trabajado con",
    "tengo una pregunta", "tengo una duda", "una pregunta",
    "una duda", "pregunta rápida", "duda rápida",
    "te pregunto", "le pregunto",
    "permíteme preguntar", "permítame preguntar",
    "déjame preguntar", "déjeme preguntar",
    "qué tal es", "qué tal son",
    "qué te resulta", "qué le resulta",
    "qué crees", "qué cree", "qué creen",
    "qué dirías", "qué diría", "qué dirían",
    // Infinitivos a secas
    "mencionarme", "mencionarnos", "mencionarles",
    "decirme", "decirnos", "decirles",
    "contarme", "contarnos", "contarles",
    "explicarme", "explicarnos", "explicarles",
    "mostrarme", "mostrarnos", "mostrarles",
    "indicarme", "indicarnos", "indicarles",
    "darme", "darnos", "darles",
    "nombrarme", "nombrarnos", "describirme",
    "describirnos", "describirles",
    "aclararme", "aclararnos", "confirmarme",
    "confirmarnos", "especificarme", "especificarnos",
    "resumirme", "resumirnos", "enumerarme",
    "enumerarnos", "listarme", "listarnos",
    "compartirme", "compartirnos", "enseñarme",
    "enseñarnos", "ayudarme con", "ayudarnos con",
    "comentarme", "comentarnos", "detallarme",
    "detallarnos", "ampliarme", "ampliarnos",
    "ponerme", "ponernos", "recomendarme", "recomendarnos",
    // Aperturas formales adicionales
    "me gustaría preguntar", "me gustaría preguntarte",
    "me gustaría preguntarle", "me gustaría preguntarles",
    "me gustaría que me", "me gustaría consultar",
    "quería preguntar", "quería preguntarte",
    "quería preguntarle", "quería preguntarles",
    "quería consultar", "quiero preguntar", "quiero preguntarte",
    "tengo otra pregunta", "tengo otra duda",
    "tendría una pregunta", "tendría una duda",
    "permíteme preguntarte", "permítame preguntarle",
    "permíteme una pregunta", "permítame una pregunta",
    "permíteme consultarte", "permítame consultarle",
    "respecto a", "con respecto a", "acerca de",
    "sobre el tema de", "sobre el tema",
    "en relación con", "en relación a",
    "hablando de", "a propósito de",
    "pasando a", "pasando al siguiente",
    "cambiando de tema", "cambiando un poco",
    "antes de", "antes de continuar", "antes de seguir",
    "para terminar", "última pregunta", "la última pregunta",
    "última duda", "la última duda",
    "te hago una pregunta", "te hago una", "te hago otra",
    "le hago una pregunta", "le hago una",
    "te quiero hacer una", "le quiero hacer una",
    "te quería hacer una", "le quería hacer una",
]

// Indirect questions — Argentinian / Río Platense (voseo)
let INDIRECT_ES_AR: [String] = [
    "contame", "contanos", "contales", "contale",
    "decime", "decinos", "decile", "deciles",
    "explicame", "explicanos", "explicale",
    "describime", "describinos", "describile",
    "podés decirme", "podés contarme", "podés explicarme", "podés compartirme",
    "me podés decir", "me podés contar", "me podés explicar", "me podés compartir",
    "me podrías contar", "me podrías decir",
    "te animarías a", "te animás a", "te animás",
    "vos qué", "y vos qué", "y vos cómo", "y vos cuándo",
    "y vos dónde", "y vos por qué",
    "qué pensás", "qué pensás vos",
    "qué te parece", "qué les parece",
    "qué onda con", "qué onda",
    "viste eso de", "viste cuando",
    "y si me contás", "y si contás", "y si me decís",
    "fijate si", "fijate cómo", "fijate cuándo",
    "contame una vez", "contame cuando", "contame cómo",
    "describime una vez", "describime cuando",
    "cómo arrancaste", "cómo te metiste", "cómo entraste", "cómo llegaste",
    "qué experiencia tenés", "qué experiencia hiciste",
    "qué hiciste cuando", "qué harías si", "qué harías vos",
    "tenés experiencia", "tenés ejemplo",
    "sabés algo", "sabés cómo", "sabés si",
    "querés contarme", "querés explicarme",
    "qué tal si", "y bueno", "y bue",
    // podés ___ verbos extendidos
    "podés mencionarme", "podés mencionarnos", "podés citar",
    "podés citarme", "podés mostrarme", "podés mostrarnos",
    "podés indicar", "podés indicarme", "podés indicarnos",
    "podés nombrar", "podés nombrarme", "podés enumerar",
    "podés listar", "podés listarme", "podés describirme",
    "podés describirnos", "podés darme", "podés darnos",
    "podés aclarar", "podés aclararme", "podés confirmar",
    "podés confirmarme", "podés especificar", "podés profundizar",
    "podés resumir", "podés ampliar", "podés detallar",
    "podés detallarme", "podés comentar", "podés ayudarme",
    "podés ayudarnos", "podés ponerme", "podés ponernos",
    "podés recomendarme", "podés tirarme",
    "me podés mencionar", "me podés citar", "me podés mostrar",
    "me podés indicar", "me podés dar", "me podés nombrar",
    "me podés enumerar", "me podés listar", "me podés describir",
    "me podés ampliar", "me podés detallar", "me podés aclarar",
    "me podés confirmar", "me podés especificar",
    "contame de", "contame sobre", "contame cómo", "contame por qué",
    "decime de", "decime sobre", "decime si", "decime cuándo",
    "decime cómo", "decime por qué",
    "mostrame", "mostranos", "mostrale", "mostrales",
    "mostrame cómo", "mostrame dónde",
    "ayudame", "ayudanos", "ayudale",
    "tirame", "tirame una", "tirame un",
    "dale contame", "dale decime",
    "che decime", "che contame", "che explicame", "che mostrame",
    "che dame", "che indicame", "che ayudame",
    "che pero", "che pero por qué", "che pero cómo",
    "mirá", "mirá decime", "mirá contame", "mirá si",
    "dale", "a ver", "a ver contame", "a ver decime",
    "en tu opinión", "según vos", "para vos",
    "desde tu punto de vista", "desde tu perspectiva",
    "a tu parecer", "a tu criterio",
    "tu opinión sobre",
    "qué pensás de eso", "qué opinás",
    "qué opinás vos", "qué opinás de",
    "qué te resulta", "qué te suena",
    "qué dirías vos", "qué harías vos",
    "se te ocurre", "se te ocurrió", "se te viene",
    "tengo una pregunta", "tengo una duda",
    "una pregunta", "una duda", "pregunta rápida",
    "te pregunto", "te quería preguntar",
    "te quiero preguntar", "te quería consultar",
    "permitime", "dejame preguntarte", "dejame consultarte",
    "alguna vez te pasó", "alguna vez viste",
    "alguna vez probaste", "alguna vez hiciste",
    "alguna vez tuviste",
    "no será que", "no será", "no es que",
    "no te parece", "no te parece que",
    // Aperturas informales / coloquiales RP
    "ahora una pregunta", "ahora te pregunto",
    "ahora va una", "ahora va una pregunta",
    "acá va una", "acá te va una", "acá va una pregunta",
    "te tiro una", "te tiro una pregunta",
    "va una pregunta", "va una duda",
    "te hago una", "te hago una pregunta", "te hago otra",
    "te pregunto algo", "te pregunto una cosa",
    "che te pregunto", "che una pregunta",
    "dale te pregunto", "dale contame algo",
    "escuchame", "escuchame una cosa",
    "escuchame algo", "pará pará",
    "pará una pregunta", "pará una cosa",
    "ya que estamos", "aprovecho para preguntarte",
    "aprovecho a preguntarte", "aprovecho y te pregunto",
    "antes que me olvide", "antes que se me olvide",
    "última pregunta", "la última pregunta",
    "una más", "una preguntita", "preguntita",
    "te quería preguntar algo", "te quería consultar algo",
    "te quería hacer una", "te quería tirar",
    "una cosita", "una cosa", "una cosa más",
    "cambiando de tema", "yendo a otra cosa",
    "yendo a otro tema", "saliendo de ahí",
]

// Iteration / numbered question markers — English
let ITER_EN: [String] = [
    "first question", "the first question", "my first question",
    "second question", "the second question", "my second question",
    "third question", "the third question", "my third question",
    "fourth question", "the fourth question",
    "fifth question", "the fifth question",
    "next question", "the next question", "my next question",
    "another question", "another quick question",
    "one more question", "one last question",
    "last question", "the last question",
    "final question", "the final question",
    "question one", "question two", "question three",
    "question four", "question five",
    "question number one", "question number two",
    "question number three",
    "question 1", "question 2", "question 3", "question 4", "question 5",
    "i have a question", "i have another question",
    "i've got a question", "i've got another",
    "got a question", "got another question",
    "a quick question", "a quick one",
    "a question for you", "a question about",
    "moving on", "moving on to", "let's move on",
    "let's move to", "next up", "next topic",
    "next item", "next thing", "next point",
    "let's continue", "let's continue with",
    "continuing with", "continuing on",
    "switching to", "switching gears",
    "changing topic", "changing topics",
    "on a different note", "on another note",
    "speaking of", "speaking of which",
    "while we're at it", "while we're on",
    "another thing", "another item",
    "one more thing", "one more item",
]

// Iteration markers — Spanish neutral
let ITER_ES: [String] = [
    "primera pregunta", "la primera pregunta", "mi primera pregunta",
    "primer pregunta", "la primer pregunta", "mi primer pregunta",
    "segunda pregunta", "la segunda pregunta", "mi segunda pregunta",
    "tercera pregunta", "la tercera pregunta", "mi tercera pregunta",
    "tercer pregunta", "la tercer pregunta",
    "cuarta pregunta", "la cuarta pregunta",
    "quinta pregunta", "la quinta pregunta",
    "siguiente pregunta", "la siguiente pregunta",
    "próxima pregunta", "la próxima pregunta",
    "proxima pregunta", "la proxima pregunta",
    "otra pregunta", "una pregunta más", "otra preguntita",
    "última pregunta", "la última pregunta", "mi última pregunta",
    "ultima pregunta", "la ultima pregunta",
    "una pregunta final", "la pregunta final",
    "pregunta final",
    "pregunta uno", "pregunta dos", "pregunta tres",
    "pregunta cuatro", "pregunta cinco",
    "pregunta número uno", "pregunta número dos",
    "pregunta número tres",
    "pregunta 1", "pregunta 2", "pregunta 3", "pregunta 4", "pregunta 5",
    "primera duda", "la primera duda", "mi primera duda",
    "siguiente duda", "la siguiente duda",
    "última duda", "la última duda", "otra duda",
    "tengo una pregunta", "tengo otra pregunta",
    "tengo una duda", "tengo otra duda",
    "una pregunta", "una preguntita", "preguntita",
    "una pregunta rápida", "pregunta rápida",
    "una duda rápida", "duda rápida",
    "pasando a", "pasando al siguiente", "pasando al próximo",
    "pasamos a", "pasamos al siguiente",
    "vamos a la siguiente", "vamos al siguiente",
    "vamos con la siguiente", "vamos con el siguiente",
    "el siguiente punto", "el próximo punto",
    "siguiente punto", "próximo punto",
    "siguiente tema", "próximo tema", "otro tema",
    "cambiando de tema", "cambiando un poco",
    "saliendo de eso", "saliendo de ahí",
    "hablando de", "a propósito de", "a propósito",
    "ya que mencionas", "ya que mencionaste",
    "ahora bien", "ahora",
    "para cerrar", "para terminar", "para finalizar",
    "antes de terminar", "antes de cerrar",
]

// Iteration markers — Río Platense
let ITER_ES_AR: [String] = [
    "primera pregunta", "la primera pregunta",
    "primer pregunta", "la primer pregunta",
    "segunda pregunta", "la segunda pregunta",
    "tercer pregunta", "la tercer pregunta",
    "siguiente pregunta", "próxima pregunta",
    "otra pregunta", "otra preguntita",
    "última pregunta", "la última pregunta",
    "tengo una preguntita", "tengo una consultita",
    "una consultita", "consultita",
    "una preguntita", "preguntita",
    "te tiro una", "te tiro otra",
    "va una", "va una pregunta", "va una consulta",
    "acá va", "acá te va",
    "ahora va", "ahora te tiro",
    "ahora una", "ahora una pregunta",
    "pasamos a", "pasamos a la siguiente",
    "vamos a la siguiente", "vamos con la próxima",
    "vamos con la siguiente", "vamos con otra",
    "yendo a otra cosa", "yendo a otro tema",
    "cambiando de tema", "cambiando un toque",
    "saliendo de eso", "saliendo de ahí",
    "ya que estamos", "aprovecho",
    "aprovecho y te pregunto", "aprovecho a preguntarte",
    "última", "para cerrar", "para terminar",
    "antes de cerrar", "antes de terminar",
    "antes que me olvide", "antes que se me olvide",
]

let ALL_STARTERS: [String] =
    WH_EN + WH_ES + WH_ES_AR
    + AUX_EN + AUX_ES + AUX_ES_AR
    + INDIRECT_EN + INDIRECT_ES + INDIRECT_ES_AR
    + ITER_EN + ITER_ES + ITER_ES_AR

/// Prefix match with word-boundary check: prefix must be followed by end of
/// string OR a non-alphanumeric character. Without this `"explain"` would
/// match `"explainer"`.
func startsWithWord(_ text: String, prefix: String) -> Bool {
    guard text.hasPrefix(prefix) else { return false }
    let rest = text.dropFirst(prefix.count)
    guard let next = rest.first else { return true }
    return !next.isLetter && !next.isNumber
}

/// Does this sentence (or fragment) look interrogative by heuristic?
func looksLikeQuestion(_ text: String) -> Bool {
    // Normalize: lowercase, strip leading whitespace and Spanish openers.
    let lowered = text.lowercased()
    let stripped = String(
        lowered.drop(while: { $0.isWhitespace || $0 == "¿" || $0 == "¡" })
    )
    for prefix in ALL_STARTERS {
        if startsWithWord(stripped, prefix: prefix) {
            return true
        }
    }
    return false
}

/// Split into sentences by `.`, `?`, `!`. Each sentence includes its
/// trailing terminator. Trailing fragment without terminator is returned
/// separately to the caller.
func splitSentences(_ turn: String) -> (sentences: [String], trailing: String) {
    var sentences: [String] = []
    var current = ""
    let terminators: Set<Character> = [".", "?", "!"]
    for ch in turn {
        current.append(ch)
        if terminators.contains(ch) {
            sentences.append(current)
            current = ""
        }
    }
    let trailing = current.trimmingCharacters(in: .whitespacesAndNewlines)
    return (sentences, trailing)
}

/// Strict mode — only `?` endings. Used for interim transcripts.
func extractStrict(_ turn: String) -> [String] {
    var out: [String] = []
    let (sentences, _) = splitSentences(turn)
    for s in sentences {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.hasSuffix("?") && t.count > 1 {
            out.append(t)
        }
    }
    return out
}

/// Loose mode — `?` endings + heuristic-flagged statements. Used for finals.
func extractLoose(_ turn: String) -> [String] {
    var out: [String] = []
    let (sentences, trailing) = splitSentences(turn)
    for s in sentences {
        let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { continue }
        if t.hasSuffix("?") && t.count > 1 {
            out.append(t)
            continue
        }
        if looksLikeQuestion(t) {
            let cleaned = String(
                t.reversed().drop(while: { $0 == "." || $0 == "!" }).reversed()
            )
            out.append("\(cleaned) (?)")
        }
    }
    if !trailing.isEmpty {
        if trailing.hasSuffix("?") {
            out.append(trailing)
        } else if looksLikeQuestion(trailing) {
            out.append("\(trailing) (?)")
        }
    }
    return out
}

/// Normalize for dedupe: lowercase, strip trailing `(?)`, strip
/// leading/trailing whitespace AND punctuation (Spanish openers included),
/// collapse internal whitespace.
func dedupeKey(_ q: String) -> String {
    var lowered = q.lowercased()
    if lowered.hasSuffix(" (?)") {
        lowered.removeLast(4)
    }
    let punctSet: Set<Character> = ["?", "!", ".", "¿", "¡", ",", " ", "\t", "\n"]
    let trimmed = String(
        lowered.drop(while: { punctSet.contains($0) })
            .reversed()
            .drop(while: { punctSet.contains($0) })
            .reversed()
    )
    return trimmed.split(separator: " ", omittingEmptySubsequences: true)
        .joined(separator: " ")
}

// MARK: - Deepgram WebSocket client

final class DeepgramClient: NSObject, URLSessionWebSocketDelegate {
    private var task: URLSessionWebSocketTask?
    private var session: URLSession?
    private var isOpen = false
    private var pendingAudio: [Data] = []
    private let queue = DispatchQueue(label: "deepgram.client")
    private var reconnectAttempts = 0
    // Dedupe ring. With interim_results=true the same `?` sentence reappears
    // in many consecutive refining interims; the dedupe is case- and
    // punctuation-insensitive (see `dedupeKey`) so it survives
    // smart_format reformatting between interim/final/speech_final.
    private var questionCountBySpeaker: [Int: Int] = [:]
    private var emittedQuestions: [String] = []  // FIFO of dedupe keys, cap 50
    private let emittedQuestionsCap = 50

    func connect() {
        var components = URLComponents(string: "wss://api.deepgram.com/v1/listen")!
        components.queryItems = [
            URLQueryItem(name: "model", value: model),
            URLQueryItem(name: "language", value: language),
            URLQueryItem(name: "encoding", value: "linear16"),
            URLQueryItem(name: "sample_rate", value: "\(sampleRate)"),
            URLQueryItem(name: "channels", value: "1"),
            // interim_results=true → we see the `?` the instant Deepgram inserts
            // it during a refining transcript, NOT only after `endpointing`
            // declares the utterance over. Dedupe (lowercase + punctuation
            // strip) prevents the same question emitting 2-3 times as the
            // transcript refines from interim → is_final → speech_final.
            URLQueryItem(name: "interim_results", value: "true"),
            URLQueryItem(name: "diarize", value: "true"),
            URLQueryItem(name: "punctuate", value: "true"),
            URLQueryItem(name: "smart_format", value: "true"),
            URLQueryItem(name: "endpointing", value: "10"),
            URLQueryItem(name: "utterance_end_ms", value: "1000"),
        ]
        var req = URLRequest(url: components.url!)
        req.setValue("Token \(dgKey)", forHTTPHeaderField: "Authorization")

        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 30
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
        task = session?.webSocketTask(with: req)
        task?.resume()
        receiveLoop()
    }

    private func receiveLoop() {
        task?.receive { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .failure(let err):
                emit(["type": "error", "message": "ws receive: \(err.localizedDescription)"])
                self.scheduleReconnect()
            case .success(let msg):
                switch msg {
                case .string(let s):
                    self.handleMessage(s)
                case .data(let d):
                    if let s = String(data: d, encoding: .utf8) {
                        self.handleMessage(s)
                    }
                @unknown default:
                    break
                }
                self.receiveLoop()
            }
        }
    }

    private func scheduleReconnect() {
        queue.async {
            self.isOpen = false
            self.reconnectAttempts += 1
            let delay = min(Double(self.reconnectAttempts), 5.0)
            emit(["type": "status", "event": "ws_reconnecting",
                  "details": "delay=\(delay) attempt=\(self.reconnectAttempts)"])
            DispatchQueue.global().asyncAfter(deadline: .now() + delay) { [weak self] in
                self?.connect()
            }
        }
    }

    private func handleMessage(_ json: String) {
        guard let data = json.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return }

        if let t = obj["type"] as? String, t != "Results" { return }

        // We process BOTH interim and final transcripts now (interim_results=true).
        // `is_final` gates the heuristic strictness — see extractStrict vs
        // extractLoose. The dedupe ring (`emittedQuestions`) prevents emission
        // of the same question more than once as the transcript refines.
        let isFinal = obj["is_final"] as? Bool ?? false

        let channel = obj["channel"] as? [String: Any]
        let alternatives = channel?["alternatives"] as? [[String: Any]]
        guard let alt = alternatives?.first else { return }
        let transcript = (alt["transcript"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if transcript.isEmpty { return }

        // Pick speaker — first word with a speaker tag, else 0.
        let words = alt["words"] as? [[String: Any]] ?? []
        let sp = words.compactMap { $0["speaker"] as? Int }.first ?? 0

        // Live line — instant feedback so a long monologue shows text right
        // away instead of waiting for is_final (which Deepgram holds until a
        // pause). The UI renders this as an in-place updating line, then
        // clears it when the utterance finalizes and the sentences commit.
        if !isFinal {
            emit(["type": "live", "speaker": sp, "text": transcript])
        } else {
            emit(["type": "live", "speaker": sp, "text": ""])
        }

        // Per-sentence routing: each sentence goes to exactly ONE lane
        // (question or block). Shared dedup ring means the two streams never
        // collide on the same content. Interim only commits obvious `?`
        // questions early; everything else is covered by the live line until
        // is_final, then routed sentence-by-sentence (compact, not paragraphs).
        let items: [(String, Bool)] = classifySentences(transcript, isFinal: isFinal)
        for (sentence, isQuestion) in items {
            let key = dedupeKey(sentence)
            if key.isEmpty { continue }
            if emittedQuestions.contains(key) { continue }
            emittedQuestions.append(key)
            if emittedQuestions.count > emittedQuestionsCap {
                emittedQuestions.removeFirst()
            }
            if isQuestion {
                questionCountBySpeaker[sp, default: 0] += 1
                let count = questionCountBySpeaker[sp] ?? 0
                emit(["type": "question", "speaker": sp, "count": count, "text": sentence])
            } else {
                emit(["type": "block", "speaker": sp, "text": sentence])
            }
        }
    }

    /// Splits a transcript into sentences, each tagged question/statement.
    /// Interim: only `?`-terminated sentences (early commit). Final: every
    /// sentence + trailing fragment, tagged via `looksLikeQuestion`.
    private func classifySentences(_ turn: String, isFinal: Bool) -> [(String, Bool)] {
        if !isFinal {
            return extractStrict(turn).map { ($0, true) }
        }
        let (sentences, trailing) = splitSentences(turn)
        var items = sentences.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        if !trailing.isEmpty { items.append(trailing) }
        var out: [(String, Bool)] = []
        for raw in items {
            let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            if s.count <= 1 { continue }
            let isQ = s.hasSuffix("?") || looksLikeQuestion(s)
            out.append((s, isQ))
        }
        return out
    }

    func sendAudio(_ data: Data) {
        queue.async {
            if !self.isOpen {
                // Buffer until WS opens; cap at 200KB to avoid runaway memory.
                if self.pendingAudio.count < 200 {
                    self.pendingAudio.append(data)
                }
                return
            }
            self.task?.send(.data(data)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws send: \(e.localizedDescription)"])
                }
            }
        }
    }

    /// Send a Deepgram `KeepAlive` JSON message. Used when VAD is gating the
    /// audio stream — without it, the WS closes after ~10s of inactivity.
    func sendKeepAlive() {
        queue.async {
            guard self.isOpen, let task = self.task else { return }
            let msg = #"{"type":"KeepAlive"}"#
            task.send(.string(msg)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws keepalive: \(e.localizedDescription)"])
                }
            }
        }
    }

    /// Send a Deepgram `Finalize` message. Forces Deepgram to finalize the
    /// pending interim and return is_final immediately. Called when the VAD
    /// detects the speaker stopped — because we gate trailing silence,
    /// Deepgram's endpointing clock never fires on its own, so without this
    /// the last utterance hangs in the live line and never commits to a chip.
    func sendFinalize() {
        queue.async {
            guard self.isOpen, let task = self.task else { return }
            let msg = #"{"type":"Finalize"}"#
            task.send(.string(msg)) { err in
                if let e = err {
                    emit(["type": "error", "message": "ws finalize: \(e.localizedDescription)"])
                }
            }
        }
    }

    // URLSessionWebSocketDelegate
    func urlSession(_ session: URLSession,
                    webSocketTask: URLSessionWebSocketTask,
                    didOpenWithProtocol protocol: String?) {
        queue.async {
            self.isOpen = true
            self.reconnectAttempts = 0
            emit(["type": "status", "event": "ws_open", "details": "model=\(model)"])
            let pending = self.pendingAudio
            self.pendingAudio.removeAll()
            for d in pending {
                self.task?.send(.data(d)) { _ in }
            }
        }
    }

    func urlSession(_ session: URLSession,
                    webSocketTask: URLSessionWebSocketTask,
                    didCloseWith closeCode: URLSessionWebSocketTask.CloseCode,
                    reason: Data?) {
        let reasonStr = reason.flatMap { String(data: $0, encoding: .utf8) } ?? ""
        emit(["type": "status", "event": "ws_closed",
              "details": "code=\(closeCode.rawValue) reason=\(reasonStr)"])
        scheduleReconnect()
    }
}

// We hold the client but defer connecting until capture actually starts —
// otherwise Deepgram closes the WS for "no data received" while we wait for
// the user to click Allow on the Screen Recording prompt.
let dg = DeepgramClient()

// MARK: - Audio capture

final class AudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    var stream: SCStream?
    let bufferQueue = DispatchQueue(label: "deepgram.audio")
    // VAD state — touched only from bufferQueue, so no extra lock needed.
    var hangoverRemaining: Int = 0
    var lastSentAt: Date = Date()
    var keepAliveTimer: DispatchSourceTimer?
    var voicedBuffersSent: Int = 0
    var silencedBuffersDropped: Int = 0

    func start() async throws {
        // NOTE: We intentionally do NOT use CGPreflightScreenCaptureAccess() — on
        // macOS Sequoia with ad-hoc-signed apps, that API returns `false` even
        // when the user has explicitly enabled the toggle in System Settings.
        // Instead, we just try the actual SCK API and trust its error to tell
        // us whether the grant is real. CGRequestScreenCaptureAccess() is still
        // called as a no-op-if-granted way to surface the first-time prompt.
        let preflight = CGRequestScreenCaptureAccess()
        emit(["type": "status", "event": "preflight", "details": "preflight=\(preflight)"])

        // Probe SCShareableContent — this is what truly fails if TCC denies us.
        let content: SCShareableContent
        do {
            content = try await SCShareableContent.excludingDesktopWindows(
                false, onScreenWindowsOnly: true
            )
        } catch {
            let ns = error as NSError
            // -3801 / TCC errors mean access is genuinely denied. Anything else
            // is unexpected and we surface it as-is.
            if ns.code == -3801 || ns.localizedDescription.contains("TCC") {
                let msg = "Screen Recording denied by macOS. Add DeepgramLive to System Settings → Privacy & Security → Screen Recording (path: ~/apps/devops-spike/deepgram-live/build/DeepgramLive.app), QUIT this process completely, then relaunch ./run.sh. Sequoia is strict — the toggle must be on BEFORE this process starts."
                emit(["type": "error", "message": msg])
                throw NSError(domain: "deepgramlive", code: 2, userInfo: [
                    NSLocalizedDescriptionKey: msg
                ])
            }
            emit(["type": "error", "message": "SCK probe: \(error.localizedDescription)"])
            throw error
        }
        guard let display = content.displays.first else {
            throw NSError(domain: "deepgramlive", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "no SCDisplay available"])
        }
        emit(["type": "status", "event": "display_picked",
              "details": "id=\(display.displayID) \(display.width)x\(display.height)"])

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.sampleRate = sampleRate
        config.channelCount = 1
        if #available(macOS 14.4, *) {
            config.excludesCurrentProcessAudio = true
        }
        config.width = 2
        config.height = 2
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.showsCursor = false

        let filter = SCContentFilter(display: display, excludingWindows: [])
        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(self, type: .audio, sampleHandlerQueue: bufferQueue)
        try await stream.startCapture()
        self.stream = stream
        emit(["type": "status", "event": "capture_started",
              "details": "lang=\(language) sampleRate=\(sampleRate)"])
        // Connect to Deepgram only after capture is live, so the WS doesn't time
        // out for lack of audio while we wait for TCC / startCapture.
        dg.connect()

        // Keepalive: when VAD gates a long silence (e.g., paused video), Deepgram
        // would close the WS in ~10s. Fire a KeepAlive message every
        // `keepAliveInterval` if we haven't sent audio recently.
        let timer = DispatchSource.makeTimerSource(queue: bufferQueue)
        timer.schedule(deadline: .now() + keepAliveInterval, repeating: keepAliveInterval)
        timer.setEventHandler { [weak self] in
            guard let self = self else { return }
            let idleFor = Date().timeIntervalSince(self.lastSentAt)
            if idleFor >= keepAliveInterval {
                dg.sendKeepAlive()
            }
        }
        timer.resume()
        keepAliveTimer = timer
    }

    // Capture restart state. SCStream stops on a variety of OS-side conditions
    // (display sleep/wake, audio routing change, capture target gone, transient
    // CoreAudio glitch). Exiting on those events kills LSTN silently — instead
    // we backoff and re-init capture so the user doesn't have to toggle LSTN
    // back on. The WS auto-reconnect (scheduleReconnect) handles the network
    // side; this handles the audio source side.
    var captureRestartAttempts = 0
    let captureRestartCap = 5.0   // seconds, matches WS reconnect cap

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        emit(["type": "status", "event": "capture_stopped",
              "details": error.localizedDescription])
        // Tear down the dead stream + keepalive timer so we don't leak.
        self.stream = nil
        keepAliveTimer?.cancel()
        keepAliveTimer = nil

        captureRestartAttempts += 1
        let delay = min(Double(captureRestartAttempts), captureRestartCap)
        emit(["type": "status", "event": "capture_restarting",
              "details": "delay=\(delay) attempt=\(captureRestartAttempts)"])

        Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
            guard let self = self else { return }
            do {
                try await self.start()
                self.captureRestartAttempts = 0
            } catch {
                emit(["type": "error",
                      "message": "capture restart failed: \(error.localizedDescription)"])
                // Don't give up — schedule another attempt on the same backoff.
                // Pretend the OS just stopped us again so the same path retries.
                self.stream(stream, didStopWithError: error)
            }
        }
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .audio else { return }
        guard let block = CMSampleBufferGetDataBuffer(sampleBuffer) else { return }
        var len: Int = 0
        var total: Int = 0
        var ptr: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(
            block, atOffset: 0,
            lengthAtOffsetOut: &len, totalLengthOut: &total,
            dataPointerOut: &ptr
        ) == kCMBlockBufferNoErr, let raw = ptr else { return }

        let frameCount = total / MemoryLayout<Float>.size
        if frameCount == 0 { return }
        let floats = UnsafeRawPointer(raw).bindMemory(to: Float.self, capacity: frameCount)

        // VAD gate — compute peak in this buffer. Below threshold AND past
        // hangover ⇒ drop the buffer entirely (don't bill against Deepgram).
        var peak: Float = 0
        for i in 0..<frameCount {
            let a = abs(floats[i])
            if a > peak { peak = a }
        }
        let voiced = peak >= vadPeakThreshold
        var justSilenced = false
        if voiced {
            hangoverRemaining = hangoverBuffers
        } else if hangoverRemaining > 0 {
            hangoverRemaining -= 1
            // Edge fires once per utterance: the buffer where hangover hits 0.
            if hangoverRemaining == 0 { justSilenced = true }
        }
        guard voiced || hangoverRemaining > 0 else {
            // Speaker stopped — force Deepgram to finalize the pending interim
            // so the live line commits to chips instead of hanging (we gate
            // trailing silence, so endpointing alone never fires).
            if justSilenced { dg.sendFinalize() }
            silencedBuffersDropped += 1
            // Periodic visibility into how much audio we're saving.
            if silencedBuffersDropped % 100 == 0 {
                let voicedPct = Double(voicedBuffersSent) /
                                max(1, Double(voicedBuffersSent + silencedBuffersDropped)) * 100
                emit(["type": "vad",
                      "dropped": silencedBuffersDropped,
                      "sent": voicedBuffersSent,
                      "voicedPct": voicedPct])
            }
            return
        }

        // Convert Float32 [-1, 1] → Int16 LE (linear16 — Deepgram's preferred encoding).
        var int16 = [Int16](repeating: 0, count: frameCount)
        for i in 0..<frameCount {
            let clipped = max(-1.0, min(1.0, floats[i]))
            int16[i] = Int16(clipped * 32767)
        }
        let bytes: Data = int16.withUnsafeBytes { Data($0) }
        dg.sendAudio(bytes)
        voicedBuffersSent += 1
        lastSentAt = Date()
    }
}

// MARK: - Entry point

let capture = AudioCapture()

let sigintSource = DispatchSource.makeSignalSource(signal: SIGINT, queue: .main)
signal(SIGINT, SIG_IGN)
sigintSource.setEventHandler {
    print("\n[main] SIGINT — stopping")
    exit(0)
}
sigintSource.resume()

Task {
    do {
        try await capture.start()
    } catch {
        emit(["type": "error", "message": "starting capture: \(error.localizedDescription)"])
        exit(1)
    }
}

print("[main] deepgram-live running. Play audio (call / video / app) and watch transcripts.")
print("[main] Showing finalized utterances only. Toggle showInterim=true in main.swift for per-word interim.")
RunLoop.main.run()
