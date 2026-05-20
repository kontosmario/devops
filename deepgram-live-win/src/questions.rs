// Question detection. Two paths:
//
//  STRICT — applied to interim transcripts. Emits ONLY sentences ending in `?`.
//  We avoid emitting heuristic matches on interims because the growing
//  transcript would emit "tell me", "tell me about", "tell me about your",
//  etc. as separate questions before settling.
//
//  LOOSE — applied to final transcripts. Same `?` detection PLUS a wide
//  heuristic that catches interrogative-intent statements: WH-pronoun
//  starters, subject-aux inversion (yes/no questions), indirect question
//  phrases ("tell me", "could you describe"), and interview-specific
//  prompts ("your experience with", "describe a time").
//
//  Coverage: English, neutral/peninsular Spanish, and Argentine / Río
//  Platense Spanish (voseo: contame, decime, podés, querés, etc.). Lists
//  are deliberately broad — false positives in this use case are a feature,
//  not a bug (better to surface a non-question than miss a real one).

use std::collections::VecDeque;

const EMITTED_QUESTIONS_CAP: usize = 50;

// === WH-pronouns / open-question starters ============================
//
// Each list is intentionally long. Word-boundary matching means
// "describe" doesn't match "describes" — we don't lose precision by
// adding more entries. Total target across all categories: 700+.
// English.
const WH_EN: &[&str] = &[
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
    // WH + verb (common opener combinations)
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
    // Open-ended starters that behave like WH
    "how about", "what about", "how's", "what's",
    "how was", "how were", "how is",
];

// Spanish, neutral. Smart-format will often insert `¿` — `dedupe_key`
// strips it so the canonical key matches across openings.
const WH_ES: &[&str] = &[
    // Bare WH
    "qué", "cómo", "por qué", "para qué", "dónde", "adónde",
    "cuándo", "cuál", "cuáles", "cuánto", "cuántos", "cuántas", "cuánta",
    "quién", "quiénes",
    // Prepositional WH
    "de dónde", "a dónde", "en qué", "a qué", "con qué", "de qué",
    "sin qué", "sobre qué", "tras qué",
    "para quién", "por quién", "con quién", "de quién", "sin quién",
    "por dónde", "hasta dónde", "desde dónde",
    "hasta cuándo", "desde cuándo", "hace cuánto",
    // WH + verbo
    "qué es", "qué hay", "qué tiene", "qué tienes", "qué tienen",
    "qué pasa", "qué pasó", "qué pasará", "qué sucede", "qué sucedió",
    "qué hace", "qué haces", "qué hacen", "qué hizo",
    "cómo es", "cómo se", "cómo está", "cómo están", "cómo van", "cómo voy",
    "cómo hace", "cómo haces", "cómo hizo", "cómo lo hace",
    "por qué no", "por qué sí", "por qué es", "por qué hay",
    "cuándo es", "cuándo va", "cuándo fue", "para cuándo",
    "dónde es", "dónde está", "dónde están", "dónde queda",
    "cuál es", "cuáles son", "cuál fue", "cuál sería",
    // Compounds
    "qué tan", "qué tanto", "qué tal", "qué tal te",
    "cómo te", "cómo le", "cómo se",
];

// Spanish Río Platense — voseo-flavored WH compounds. WH_ES covers
// the base pronouns; this adds the verb-conjugation-specific patterns
// that ONLY appear in Argentine/Uruguayan Spanish.
const WH_ES_AR: &[&str] = &[
    "qué onda", "qué onda con", "qué pinta", "qué pinta tiene",
    "qué cara", "qué tal", "qué tal te", "qué tal con",
    "qué hacés", "qué hacías", "qué hiciste",
    "qué decís", "qué dicen", "qué dijiste",
    "qué pensás", "qué pensás vos", "qué pensás de",
    "qué te parece", "qué te parece si", "qué les parece",
    "qué tan", "qué tanto",
    "cómo te va", "cómo te fue", "cómo te va con",
    "cómo lo ves", "cómo viene", "cómo vas con",
    "cómo te llevás", "cómo te llevás con",
    "y vos qué", "y vos cómo", "y vos cuándo", "y vos dónde",
    "y vos por qué", "y vos si", "y vos qué pensás",
    "che qué", "che cómo", "che dónde", "che cuándo", "che por qué",
    "y entonces qué", "y ahora qué",
];

// === Subject-Aux inversion (yes/no questions, English) ===============
//
// English yes/no questions are formed by aux + subject ("Are you...",
// "Do they...", "Has she..."). The full cross-product would be huge so we
// enumerate only the productive auxiliary forms paired with the common
// pronouns and demonstratives. Mid-sentence matches are ignored because
// our `starts_with_word` check anchors to start-of-fragment.
const AUX_EN: &[&str] = &[
    "do you",
    "do i",
    "do we",
    "do they",
    "do these",
    "do those",
    "does he",
    "does she",
    "does it",
    "does that",
    "does this",
    "does anyone",
    "did you",
    "did he",
    "did she",
    "did it",
    "did they",
    "did we",
    "am i",
    "am i supposed",
    "are you",
    "are we",
    "are they",
    "are these",
    "are those",
    "are there",
    "is he",
    "is she",
    "is it",
    "is this",
    "is that",
    "is there",
    "was he",
    "was she",
    "was it",
    "was that",
    "was this",
    "was there",
    "were you",
    "were we",
    "were they",
    "were these",
    "were those",
    "will you",
    "will he",
    "will she",
    "will it",
    "will they",
    "will we",
    "will there",
    "would you",
    "would he",
    "would she",
    "would they",
    "would we",
    "would it",
    "can you",
    "can he",
    "can she",
    "can it",
    "can we",
    "can they",
    "could you",
    "could he",
    "could she",
    "could we",
    "could they",
    "could it",
    "should i",
    "should you",
    "should we",
    "should they",
    "should he",
    "should she",
    "shall we",
    "shall i",
    "may i",
    "may we",
    "might you",
    "might we",
    "might they",
    "must you",
    "must we",
    "must i",
    "have you",
    "have we",
    "have they",
    "have i",
    "has he",
    "has she",
    "has it",
    "has anyone",
    "has there",
    "had you",
    "had he",
    "had she",
    "had they",
    // "is it ___" — the user explicitly requested these as a high-signal class.
    // "is it true that", "is it possible to", "is it correct", etc.
    "is it true", "is it possible", "is it correct", "is it right",
    "is it normal", "is it common", "is it safe", "is it ok",
    "is it okay", "is it fine", "is it worth", "is it really",
    "is it actually", "is it always", "is it ever",
    "is there any", "is there a", "is there anything", "is there anyone",
    "is anyone", "is anybody", "is everyone",
    "are there any", "are there", "are you sure", "are you aware",
    "are you able", "are you familiar", "are you ready", "are you ok",
    "are you okay", "are you saying", "are you suggesting",
    // Negative contractions — very common in spoken English questions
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
    // Modal + pronoun extras
    "might it", "might that", "might this",
    "must it", "must that",
    "ought you", "ought we", "ought i",
    "dare you", "dare i",
];

// === Subject-Aux (Spanish, neutral) ==================================
//
// Spanish forms yes/no questions with verb-subject inversion, but the
// auxiliary often opens the sentence ("Es cierto que...", "Hay alguna...").
// User explicitly mentioned "es cierto que" as a high-value pattern.
const AUX_ES: &[&str] = &[
    // "es ___" — copula-led
    "es cierto", "es cierto que", "es verdad", "es verdad que",
    "es correcto", "es correcto que", "es posible", "es posible que",
    "es común", "es normal", "es seguro", "es necesario", "es importante",
    "es bueno", "es malo", "es mejor", "es peor", "es válido",
    "es real", "es factible", "es viable", "es razonable",
    // "está ___"
    "está bien", "está mal", "está claro", "está confirmado",
    "está permitido", "está disponible", "está listo",
    // "hay ___"
    "hay alguna", "hay alguno", "hay algún", "hay algo",
    "hay alguien", "hay alguna forma", "hay alguna manera",
    "hay forma de", "hay manera de", "hay diferencia",
    "hay problema", "hay riesgo", "hay límite",
    // "puede ___"
    "puede ser", "puede ser que", "puede hacerse", "puede hacer",
    "puede uno", "puede explicar", "puedes explicar",
    "pueden explicar", "pueden ustedes",
    // "tiene ___"
    "tiene sentido", "tiene alguna", "tiene algún", "tienes algún",
    "tienes alguna", "tienes algo", "tienen algún", "tienen alguna",
    "tienen algo", "tiene experiencia", "tienes experiencia",
    // "existe ___"
    "existe alguna", "existe algún", "existe algo", "existe forma",
    "existe manera", "existen", "existen casos",
    // "sabe ___"
    "sabe usted", "sabes si", "sabes algo", "saben si", "saben algo",
    "sabes cómo", "saben cómo",
    // "ha ___" / "han ___"
    "ha probado", "ha intentado", "han probado", "han intentado",
    "ha visto", "han visto", "ha considerado", "han considerado",
    // "se puede ___" / "se debe ___"
    "se puede", "se podría", "se debería", "se debe",
    "se hace", "se logra",
    // "podemos ___" / "podríamos ___"
    "podemos", "podríamos", "podrías", "podría usted",
    // Interrogative ser/estar tail-led
    "será", "será que", "sería", "sería bueno", "sería posible",
    "fue", "fuiste", "fueron",
    "estarías", "estarías dispuesto", "estarían dispuestos",
];

// === Subject-Aux (Argentinian / Río Platense — voseo) ================
const AUX_ES_AR: &[&str] = &[
    // "tenés ___" — voseo
    "tenés algo", "tenés alguna", "tenés algún", "tenés idea",
    "tenés ganas", "tenés experiencia", "tenés ejemplo",
    "tenés algún ejemplo", "tenés algún caso", "tenés tiempo",
    // "sabés ___"
    "sabés algo", "sabés alguna", "sabés cómo", "sabés cuándo",
    "sabés dónde", "sabés si", "sabés qué", "sabés por qué",
    // "podés ___"
    "podés", "podés contarme", "podés decirme", "podés explicarme",
    "podés mostrarme", "podés mencionarme", "podés citar",
    "podés darme", "podés indicarme", "podés compartirme",
    // "viste ___" — very Argentinian discourse marker that flags a question
    "viste", "viste cuando", "viste cómo", "viste algo",
    "viste alguna vez", "viste si", "viste qué",
    // "querés ___"
    "querés", "querés contarme", "querés explicarme",
    "querés decirme", "querés que",
    // "te animás ___" / "te animaste ___"
    "te animás", "te animás a", "te animaste",
    "te animaste a", "te animarías",
    // "te ___" reflexive
    "te suena", "te acordás", "te acordás de", "te acordás cuando",
    "te pasó", "te pasó alguna vez",
    // "che ___" — discourse marker
    "che", "che sabés", "che tenés", "che viste",
    "che decime", "che contame", "che explicame",
    // "ves ___"
    "ves alguna", "ves algo", "ves cómo",
    // "estarías ___"
    "estarías", "estarías dispuesto", "estarías de acuerdo",
    // "hay ___" — same as ES but Argentinian uses it in distinctive ways
    "hay onda", "hay drama", "hay quilombo",
    // "alguna vez ___"
    "alguna vez", "alguna vez te", "alguna vez pasó",
];

// === Indirect questions, declarative-form (English) ==================
const INDIRECT_EN: &[&str] = &[
    "tell me",
    "tell us",
    "tell them",
    "tell everyone",
    "explain",
    "describe",
    "walk me through",
    "walk us through",
    "i'd like to know",
    "i would like to know",
    "i want to know",
    "i want to understand",
    "i'm curious about",
    "i am curious about",
    "i'm wondering",
    "i was wondering",
    "could you explain",
    "could you describe",
    "could you elaborate",
    "could you walk",
    "could you tell",
    "could you share",
    "can you explain",
    "can you describe",
    "can you elaborate",
    "can you walk",
    "can you share",
    "can you tell",
    "would you mind",
    "would you be willing",
    "share your",
    "share with me",
    "share with us",
    "let me know",
    "let's discuss",
    "let us discuss",
    "help me understand",
    "help us understand",
    "give me an example",
    "give us an example",
    "give me an idea",
    "what's your take on",
    "what's your opinion",
    "what's your view",
    "what do you think",
    "what do you feel",
    "how do you feel",
    "how do you handle",
    "how do you manage",
    "how do you approach",
    "how would you",
    "what would you",
    "talk to me about",
    "talk to us about",
    "talk about",
    "elaborate on",
    "elaborate about",
    "expand on",
    "go deeper into",
    "go into",
    "i'd love to hear",
    "we'd love to hear",
    "i'd love to understand",
    "we'd love to understand",
    "your experience with",
    "your background in",
    "your approach to",
    "your strengths",
    "your weaknesses",
    "your process",
    "your perspective on",
    "describe a time",
    "describe a situation",
    "describe an instance",
    "describe an example",
    "tell me a time",
    "tell me about a time",
    "give me a sense",
    "biggest challenge",
    "proudest accomplishment",
    "proudest moment",
    "let's talk about",
    "speak to",
    // "could you ___" — extra verbs the user explicitly requested ("mention")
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
    // Imperative-form prompts
    "give me", "give us", "show me", "show us",
    "list", "name a", "name one", "name some", "name the",
    "mention", "mention a", "mention one", "mention some",
    "outline", "summarize", "clarify", "specify",
    "provide an example", "provide examples", "provide a",
    "point me to", "point us to",
    "guide me through", "guide us through",
    "run me through", "run us through",
    "go through",
    // "let me ___"
    "let me ask", "let me know", "let us know",
    "let me get",
    // Interview/opinion variants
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
    // Polite asks
    "would you say", "would you agree", "would you consider",
    "would you describe", "would you mind sharing",
    "do you think", "do you feel", "do you believe",
    "do you agree", "do you remember", "do you recall",
    "do you have", "do you know", "do you mind",
    // Trailing-suffix style indirects
    "any reason", "any particular reason",
    "the reason being", "the question is",
    "i'm asking because", "the thing is",
    // "would you ___" / "please ___" extra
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
    // Apertura conversacional informal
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
    // Open infinitive forms
    "to mention", "to share", "to describe",
    "to explain", "to tell us", "to tell me",
];

// === Indirect questions (Spanish, neutral / peninsular) =============
const INDIRECT_ES: &[&str] = &[
    "cuéntame",
    "cuéntanos",
    "cuéntales",
    "cuente",
    "cuenten",
    "explícame",
    "explícanos",
    "explícale",
    "explique",
    "expliquen",
    "descríbeme",
    "descríbenos",
    "describe",
    "describan",
    "háblame de",
    "háblanos de",
    "habla de",
    "hablen de",
    "habla sobre",
    "habla acerca",
    "comparte tu",
    "comparte tus",
    "comparte conmigo",
    "comparte con nosotros",
    "me gustaría saber",
    "nos gustaría saber",
    "me gustaría entender",
    "nos gustaría entender",
    "quisiera saber",
    "quiero saber",
    "quiero entender",
    "quisiera entender",
    "podrías decirme",
    "podría decirme",
    "me podrías decir",
    "me podría decir",
    "podrías explicar",
    "podría explicar",
    "me podrías explicar",
    "me podría explicar",
    "podrías contar",
    "me podrías contar",
    "podría contar",
    "podrías compartir",
    "me podrías compartir",
    "déjame saber",
    "déjenme saber",
    "dame un ejemplo",
    "danos un ejemplo",
    "denme un ejemplo",
    "qué piensas",
    "qué piensa",
    "qué piensan",
    "qué opinas",
    "qué opina",
    "qué opinan",
    "cómo manejarías",
    "cómo manejas",
    "cómo manejaría",
    "qué harías",
    "qué haría",
    "qué harían",
    "tu experiencia con",
    "su experiencia con",
    "tu enfoque",
    "tu proceso",
    "tus fortalezas",
    "tus debilidades",
    "tu mayor desafío",
    "tu mayor logro",
    "logro más grande",
    "describe una vez",
    "describe una situación",
    "cuenta una vez",
    "cuenta una situación",
    "platícame",
    "platícanos",
    "platícale",
    // "podrías ___" — verbs el usuario pidió explícitamente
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
    // "podría ___" (formal usted)
    "podría mencionar", "podría mencionarme", "podría citar",
    "podría mostrarme", "podría indicarme", "podría darme",
    "podría explicarme", "podría confirmarme", "podría aclararme",
    "podría ayudarme", "podría detallarme",
    // "me podrías ___" / "me podría ___"
    "me podrías mencionar", "me podrías citar", "me podrías mostrar",
    "me podrías indicar", "me podrías dar", "me podrías nombrar",
    "me podrías enumerar", "me podrías listar", "me podrías describir",
    "me podría mencionar", "me podría citar", "me podría mostrar",
    "me podría indicar", "me podría dar", "me podría nombrar",
    // Imperativos
    "dime", "dinos", "dile", "dame", "danos",
    "muéstrame", "muéstranos", "indícame", "indícanos",
    "menciona", "menciónanos", "menciónenos", "menciónenme",
    "menciónenle", "menciónenles",
    "cita", "citemos", "nombra", "enumera", "lista",
    "detalla", "detállanos", "detállame", "amplía",
    "aclárame", "aclárenos", "confirma", "confírmame",
    "resume", "resúmenos", "resúmeme",
    "ayúdame", "ayúdanos", "ayúdenme", "ayúdennos",
    // Indirectos / opinión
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
    // Preguntas trailing-suffix
    "tengo una pregunta", "tengo una duda", "una pregunta",
    "una duda", "pregunta rápida", "duda rápida",
    "te pregunto", "le pregunto",
    "permíteme preguntar", "permítame preguntar",
    "déjame preguntar", "déjeme preguntar",
    // Pregunta indirecta clásica
    "qué tan", "qué tanto", "qué tal es", "qué tal son",
    "qué te resulta", "qué le resulta",
    "qué crees", "qué cree", "qué creen",
    "qué dirías", "qué diría", "qué dirían",
    // Infinitivos a secas (formas conversacionales: "Mencionarme los tres...")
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
    // "te hago una ___" / "te quiero ___"
    "te hago una pregunta", "te hago una", "te hago otra",
    "le hago una pregunta", "le hago una",
    "te quiero hacer una", "le quiero hacer una",
    "te quería hacer una", "le quería hacer una",
];

// === Indirect questions (Argentinian / Río Platense — voseo) ========
//
// Río Platense conjugates 2nd person singular with -ás/-és/-ís endings
// ("contás" vs "cuentas", "podés" vs "puedes", "tenés" vs "tienes",
// "sabés" vs "sabes"). The whole list below is voseo-flavored — none of
// these forms appear in neutral Latin or peninsular Spanish.
const INDIRECT_ES_AR: &[&str] = &[
    "contame",
    "contanos",
    "contales",
    "contale",
    "decime",
    "decinos",
    "decile",
    "deciles",
    "explicame",
    "explicanos",
    "explicale",
    "describime",
    "describinos",
    "describile",
    "podés decirme",
    "podés contarme",
    "podés explicarme",
    "podés compartirme",
    "me podés decir",
    "me podés contar",
    "me podés explicar",
    "me podés compartir",
    "me podrías contar",
    "me podrías decir",
    "te animarías a",
    "te animás a",
    "te animás",
    "vos qué",
    "y vos qué",
    "y vos cómo",
    "y vos cuándo",
    "y vos dónde",
    "y vos por qué",
    "qué pensás",
    "qué pensás vos",
    "qué te parece",
    "qué les parece",
    "qué onda con",
    "qué onda",
    "viste eso de",
    "viste cuando",
    "y si me contás",
    "y si contás",
    "y si me decís",
    "fijate si",
    "fijate cómo",
    "fijate cuándo",
    "contame una vez",
    "contame cuando",
    "contame cómo",
    "describime una vez",
    "describime cuando",
    "cómo arrancaste",
    "cómo te metiste",
    "cómo entraste",
    "cómo llegaste",
    "qué experiencia tenés",
    "qué experiencia hiciste",
    "qué hiciste cuando",
    "qué harías si",
    "qué harías vos",
    "tenés experiencia",
    "tenés ejemplo",
    "sabés algo",
    "sabés cómo",
    "sabés si",
    "querés contarme",
    "querés explicarme",
    "qué tal si",
    "y bueno",
    "y bue",
    // "podés ___" verbos extendidos (voseo)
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
    // "me podés ___"
    "me podés mencionar", "me podés citar", "me podés mostrar",
    "me podés indicar", "me podés dar", "me podés nombrar",
    "me podés enumerar", "me podés listar", "me podés describir",
    "me podés ampliar", "me podés detallar", "me podés aclarar",
    "me podés confirmar", "me podés especificar",
    // Imperativos voseo
    "contame", "contales", "contanos", "contale",
    "contame de", "contame sobre", "contame cuando",
    "contame cómo", "contame por qué",
    "decime", "decinos", "decile", "deciles",
    "decime de", "decime sobre", "decime si", "decime cuándo",
    "decime cómo", "decime por qué",
    "mostrame", "mostranos", "mostrale", "mostrales",
    "mostrame cómo", "mostrame dónde",
    "explicame", "explicanos", "explicale", "explicales",
    "describime", "describinos", "describile",
    "ayudame", "ayudanos", "ayudale",
    "tirame", "tirame una", "tirame un",
    "dale contame", "dale decime",
    // Discourse markers que abren preguntas
    "che decime", "che contame", "che explicame", "che mostrame",
    "che dame", "che indicame", "che ayudame",
    "che pero", "che pero por qué", "che pero cómo",
    "mirá", "mirá decime", "mirá contame", "mirá si",
    "dale", "dale decime", "dale contame",
    "a ver", "a ver contame", "a ver decime",
    // Indirectas / opinión voseo
    "en tu opinión", "según vos", "para vos",
    "desde tu punto de vista", "desde tu perspectiva",
    "a tu parecer", "a tu criterio",
    "tu opinión sobre",
    "qué pensás vos", "qué pensás de eso", "qué opinás",
    "qué opinás vos", "qué opinás de",
    "qué te resulta", "qué te suena",
    "qué dirías", "qué dirías vos",
    "qué harías", "qué harías vos",
    // "se te ocurre"
    "se te ocurre", "se te ocurrió", "se te viene",
    // Preguntas indirectas / "tengo una pregunta"
    "tengo una pregunta", "tengo una duda",
    "una pregunta", "una duda", "pregunta rápida",
    "te pregunto", "te quería preguntar",
    "te quiero preguntar", "te quería consultar",
    "permitime", "dejame preguntarte", "dejame consultarte",
    // "alguna vez ___"
    "alguna vez te pasó", "alguna vez viste",
    "alguna vez probaste", "alguna vez hiciste",
    "alguna vez tuviste",
    // "¿no? / ¿viste? / ¿dale?" — tags al inicio
    "no será que", "no será", "no es que",
    "no te parece", "no te parece que",
    // Aperturas informales / coloquiales típicas de RP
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
    // Cambio de tema RP
    "cambiando de tema", "yendo a otra cosa",
    "yendo a otro tema", "saliendo de ahí",
];

// === Iteration / numbered question markers ==========================
//
// In meetings/interviews speakers often introduce questions with explicit
// numbering ("first question", "la primera pregunta", "siguiente pregunta")
// or topic markers ("moving on to", "pasando a"). These are strong signals
// that what follows is interrogative even if the speaker doesn't use a
// `?` or a WH-pronoun.
const ITER_EN: &[&str] = &[
    // Ordinal "___ question"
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
    // "question N"
    "question one", "question two", "question three",
    "question four", "question five",
    "question number one", "question number two",
    "question number three",
    "question 1", "question 2", "question 3", "question 4", "question 5",
    // Generic question reference
    "i have a question", "i have another question",
    "i've got a question", "i've got another",
    "got a question", "got another question",
    "a quick question", "a quick one",
    "a question for you", "a question about",
    // Topic / iteration transitions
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
];

const ITER_ES: &[&str] = &[
    // "___ pregunta" ordinal (incl. apocopadas comunes)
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
    "pregunta final", "una pregunta más",
    // "pregunta N"
    "pregunta uno", "pregunta dos", "pregunta tres",
    "pregunta cuatro", "pregunta cinco",
    "pregunta número uno", "pregunta número dos",
    "pregunta número tres",
    "pregunta 1", "pregunta 2", "pregunta 3", "pregunta 4", "pregunta 5",
    // "primera duda" / análogos
    "primera duda", "la primera duda", "mi primera duda",
    "siguiente duda", "la siguiente duda",
    "última duda", "la última duda", "otra duda",
    // Apertura genérica
    "tengo una pregunta", "tengo otra pregunta",
    "tengo una duda", "tengo otra duda",
    "una pregunta", "una preguntita", "preguntita",
    "una pregunta rápida", "pregunta rápida",
    "una duda rápida", "duda rápida",
    // Transiciones de tema/iteración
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
    // Cierre / preguntas finales
    "para cerrar", "para terminar", "para finalizar",
    "antes de terminar", "antes de cerrar",
];

const ITER_ES_AR: &[&str] = &[
    // Ordinal voseo (apocope frequent: "primer pregunta")
    "primera pregunta", "la primera pregunta",
    "primer pregunta", "la primer pregunta",
    "segunda pregunta", "la segunda pregunta",
    "tercer pregunta", "la tercer pregunta",
    "siguiente pregunta", "próxima pregunta",
    "otra pregunta", "otra preguntita",
    "última pregunta", "la última pregunta",
    // Apertura conversacional típica RP
    "tengo una preguntita", "tengo una consultita",
    "una consultita", "consultita",
    "una preguntita", "preguntita",
    "te tiro una", "te tiro otra",
    "va una", "va una pregunta", "va una consulta",
    "acá va", "acá te va",
    "ahora va", "ahora te tiro",
    "ahora una", "ahora una pregunta",
    // Transiciones de tema RP
    "pasamos a", "pasamos a la siguiente",
    "vamos a la siguiente", "vamos con la próxima",
    "vamos con la siguiente", "vamos con otra",
    "yendo a otra cosa", "yendo a otro tema",
    "cambiando de tema", "cambiando un toque",
    "saliendo de eso", "saliendo de ahí",
    "ya que estamos", "aprovecho",
    "aprovecho y te pregunto", "aprovecho a preguntarte",
    // Cierre RP
    "última", "para cerrar", "para terminar",
    "antes de cerrar", "antes de terminar",
    "antes que me olvide", "antes que se me olvide",
];

pub struct QuestionExtractor {
    emitted: VecDeque<String>,
}

impl QuestionExtractor {
    pub fn new() -> Self {
        Self {
            emitted: VecDeque::with_capacity(EMITTED_QUESTIONS_CAP),
        }
    }

    /// Extract questions from a transcript.
    ///
    /// `is_final` gates the heuristic: interim transcripts (false) only emit
    /// strict `?`-terminated sentences to avoid spamming partial heuristic
    /// matches from a growing transcript ("tell me", "tell me about", ...).
    /// Final transcripts (true) emit `?` sentences PLUS heuristic-flagged
    /// statements that look interrogative.
    pub fn extract_new(&mut self, turn: &str, is_final: bool) -> Vec<String> {
        let candidates = if is_final {
            extract_loose(turn)
        } else {
            extract_strict(turn)
        };

        let mut out = Vec::new();
        for q in candidates {
            let key = dedupe_key(&q);
            if key.is_empty() {
                continue;
            }
            if self.emitted.iter().any(|prev| prev == &key) {
                continue;
            }
            self.emitted.push_back(key);
            if self.emitted.len() > EMITTED_QUESTIONS_CAP {
                self.emitted.pop_front();
            }
            out.push(q);
        }
        out
    }

    /// Unified per-sentence classifier. Each sentence routes to exactly ONE
    /// lane (question or block) so the two streams never collide on the same
    /// content. Dedup is shared across both lanes via the same ring.
    ///
    /// Interim (`is_final=false`): only `?`-terminated sentences (early commit
    /// of obvious questions; everything else is shown via the live line). Final
    /// (`is_final=true`): every sentence, tagged as question or statement.
    pub fn classify_new(&mut self, turn: &str, is_final: bool) -> Vec<Classified> {
        let mut out = Vec::new();
        if !is_final {
            for q in extract_strict(turn) {
                if self.dedup_ok(&q) {
                    out.push(Classified { text: q, is_question: true });
                }
            }
            return out;
        }
        // Final: split into all complete sentences + the trailing fragment.
        let mut items: Vec<String> =
            split_sentences(turn).iter().map(|s| s.trim().to_string()).collect();
        if let Some(t) = trailing_fragment(turn) {
            items.push(t);
        }
        for raw in items {
            let s = raw.trim();
            if s.chars().count() <= 1 {
                continue;
            }
            if self.dedup_ok(s) {
                let is_question = s.ends_with('?') || looks_like_question(s);
                out.push(Classified {
                    text: s.to_string(),
                    is_question,
                });
            }
        }
        out
    }

    fn dedup_ok(&mut self, s: &str) -> bool {
        let key = dedupe_key(s);
        if key.is_empty() || self.emitted.iter().any(|prev| prev == &key) {
            return false;
        }
        self.emitted.push_back(key);
        if self.emitted.len() > EMITTED_QUESTIONS_CAP {
            self.emitted.pop_front();
        }
        true
    }
}

/// One classified sentence: the text plus whether it reads as a question.
pub struct Classified {
    pub text: String,
    pub is_question: bool,
}

/// Strict mode: only sentences ending in `?`. Used for interim transcripts.
fn extract_strict(turn: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for sentence in split_sentences(turn) {
        let trimmed = sentence.trim();
        if trimmed.ends_with('?') && trimmed.chars().count() > 1 {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Loose mode: `?` endings PLUS heuristic-flagged statements. Used for final
/// transcripts where the text has stabilized.
fn extract_loose(turn: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for sentence in split_sentences(turn) {
        let trimmed = sentence.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.ends_with('?') && trimmed.chars().count() > 1 {
            out.push(trimmed.to_string());
            continue;
        }
        if looks_like_question(trimmed) {
            // Mark heuristic matches with `(?)` so the UI can render them
            // differently from punctuated questions if it wants. Doesn't
            // affect dedupe key.
            out.push(format!("{} (?)", trimmed.trim_end_matches(['.', '!'])));
        }
    }
    // Handle trailing fragment (text without terminator).
    if let Some(tail) = trailing_fragment(turn) {
        if !tail.is_empty() {
            if tail.ends_with('?') {
                out.push(tail.to_string());
            } else if looks_like_question(&tail) {
                out.push(format!("{} (?)", tail));
            }
        }
    }
    out
}

/// Sentence splitter: yields each sentence WITH its trailing terminator
/// (`.`, `?`, `!`). Trailing fragment without terminator is not included
/// here — handled separately in loose mode.
fn split_sentences(turn: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in turn.chars() {
        current.push(ch);
        if ch == '.' || ch == '?' || ch == '!' {
            out.push(current.clone());
            current.clear();
        }
    }
    out
}

/// Return the trailing fragment of the turn (text after the last terminator).
fn trailing_fragment(turn: &str) -> Option<String> {
    let mut current = String::new();
    for ch in turn.chars() {
        if ch == '.' || ch == '?' || ch == '!' {
            current.clear();
        } else {
            current.push(ch);
        }
    }
    let trimmed = current.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Heuristic match: does this sentence (or fragment) look like a question?
fn looks_like_question(text: &str) -> bool {
    // Normalize: lowercase, strip leading `¿`/`¡` (Spanish openers),
    // strip leading whitespace.
    let lowered = text.to_lowercase();
    let stripped = lowered
        .trim_start_matches(|c: char| c.is_whitespace() || c == '¿' || c == '¡');

    for set in [
        WH_EN, WH_ES, WH_ES_AR,
        AUX_EN, AUX_ES, AUX_ES_AR,
        INDIRECT_EN, INDIRECT_ES, INDIRECT_ES_AR,
        ITER_EN, ITER_ES, ITER_ES_AR,
    ] {
        for prefix in set.iter() {
            if starts_with_word(stripped, prefix) {
                return true;
            }
        }
    }
    false
}

/// Prefix match with word-boundary check: the prefix must be followed by
/// end-of-string OR a non-alphanumeric character (space, punctuation).
/// Without this `"explain"` would match `"explainer"`.
fn starts_with_word(text: &str, prefix: &str) -> bool {
    if !text.starts_with(prefix) {
        return false;
    }
    let rest = &text[prefix.len()..];
    rest.chars()
        .next()
        .map(|c| !c.is_alphanumeric())
        .unwrap_or(true)
}

/// Normalize for dedupe: lowercase, strip leading/trailing whitespace AND
/// punctuation (including Spanish openers `¿` `¡`), strip the `(?)` suffix
/// our heuristic adds, collapse internal whitespace.
fn dedupe_key(q: &str) -> String {
    let lowered = q.to_lowercase();
    let no_suffix = lowered.trim_end_matches(" (?)").trim();
    let trimmed: String = no_suffix
        .trim_matches(|c: char| {
            c.is_whitespace()
                || c == '?'
                || c == '!'
                || c == '.'
                || c == '¿'
                || c == '¡'
                || c == ','
        })
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    trimmed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ext() -> QuestionExtractor {
        QuestionExtractor::new()
    }

    #[test]
    fn strict_emits_question_marks_only() {
        let qs = extract_strict("How are you doing today?");
        assert_eq!(qs, vec!["How are you doing today?".to_string()]);
    }

    #[test]
    fn strict_ignores_statements_even_with_starter() {
        let qs = extract_strict("Tell me about your experience.");
        assert!(qs.is_empty(), "strict mode must skip non-? statements");
    }

    #[test]
    fn loose_catches_indirect_questions_en() {
        let qs = extract_loose("Tell me about your experience.");
        assert_eq!(qs.len(), 1);
        assert!(qs[0].starts_with("Tell me about your experience"));
    }

    #[test]
    fn loose_catches_subject_aux_en() {
        let qs = extract_loose("Are you familiar with Kubernetes.");
        assert_eq!(qs.len(), 1);
    }

    #[test]
    fn loose_catches_argentine_voseo() {
        let qs = extract_loose("Contame una vez que tuviste un bug en producción.");
        assert_eq!(qs.len(), 1, "must catch 'contame'");

        let qs = extract_loose("Podés explicarme cómo lo resolviste.");
        assert_eq!(qs.len(), 1, "must catch 'podés explicarme'");

        let qs = extract_loose("Y vos qué pensás de eso.");
        assert_eq!(qs.len(), 1, "must catch 'y vos qué'");
    }

    #[test]
    fn loose_catches_spanish_neutral() {
        let qs = extract_loose("Cuéntame sobre tu experiencia.");
        assert_eq!(qs.len(), 1);
    }

    #[test]
    fn loose_strips_spanish_openers_in_dedupe() {
        let mut e = ext();
        let v1 = e.extract_new("¿Cómo estás?", true);
        let v2 = e.extract_new("cómo estás", true);
        assert_eq!(v1.len(), 1);
        assert_eq!(v2.len(), 0, "must dedupe across ¿ opener");
    }

    #[test]
    fn loose_word_boundary_blocks_partial() {
        // "describes" starts with "describe" but the word boundary check
        // should block this from being flagged as a question.
        assert!(!looks_like_question("Describes the architecture"));
    }

    #[test]
    fn dedupe_normalizes_case_and_punctuation() {
        let mut e = ext();
        let interim = e.extract_new("what time is it?", false);
        let final_v = e.extract_new("What time is it?", true);
        assert_eq!(interim.len(), 1);
        assert_eq!(final_v.len(), 0);
    }

    #[test]
    fn dedupe_normalizes_heuristic_suffix() {
        let mut e = ext();
        let v1 = e.extract_new("Tell me about Kubernetes.", true);
        // Same content with `?` punctuation should dedupe.
        let v2 = e.extract_new("Tell me about Kubernetes?", true);
        assert_eq!(v1.len(), 1);
        assert_eq!(v2.len(), 0);
    }

    #[test]
    fn ignores_pure_statements() {
        let qs = extract_loose("The system handles 10k RPS reliably.");
        assert!(qs.is_empty());
    }

    #[test]
    fn trailing_fragment_question_no_terminator() {
        let qs = extract_loose("Done. How do you handle scale");
        // No terminator on the trailing fragment but matches "how".
        assert_eq!(qs.len(), 1);
    }

    #[test]
    fn loose_catches_podrias_mencionarme_es() {
        // User explicit request.
        let qs = extract_loose("Podrías mencionarme los tres principales.");
        assert_eq!(qs.len(), 1, "must catch 'podrías mencionarme'");

        let qs = extract_loose("Podrías decirme cuáles son los riesgos.");
        assert_eq!(qs.len(), 1, "must catch 'podrías decirme'");

        let qs = extract_loose("Podrías contarme tu experiencia.");
        assert_eq!(qs.len(), 1, "must catch 'podrías contarme'");
    }

    #[test]
    fn loose_catches_is_it_true_en() {
        // User explicit request — "IS ..." as in "is it true that".
        let qs = extract_loose("Is it true that you used Rust at Stripe.");
        assert_eq!(qs.len(), 1, "must catch 'is it true'");

        let qs = extract_loose("Is it possible to do this without locking.");
        assert_eq!(qs.len(), 1, "must catch 'is it possible'");
    }

    #[test]
    fn loose_catches_es_cierto_que() {
        // User explicit reference: "es cierto que".
        let qs = extract_loose("Es cierto que la latencia bajó 70 por ciento.");
        assert_eq!(qs.len(), 1, "must catch 'es cierto que' as AUX_ES");

        let qs = extract_loose("Es verdad que usaron Kubernetes.");
        assert_eq!(qs.len(), 1, "must catch 'es verdad que'");
    }

    #[test]
    fn loose_catches_voseo_aux() {
        let qs = extract_loose("Tenés algún ejemplo de eso.");
        assert_eq!(qs.len(), 1, "must catch 'tenés algún'");

        let qs = extract_loose("Sabés cómo lo hicieron.");
        assert_eq!(qs.len(), 1, "must catch 'sabés cómo'");

        let qs = extract_loose("Podés mencionarme los detalles.");
        assert_eq!(qs.len(), 1, "must catch 'podés mencionarme'");
    }

    #[test]
    fn loose_catches_bare_infinitive_es() {
        // User explicit: 'mencionarme' a secas.
        let qs = extract_loose("Mencionarme los tres principales puntos.");
        assert_eq!(qs.len(), 1, "must catch 'mencionarme' bare");

        let qs = extract_loose("Decirme cuál fue el peor incidente.");
        assert_eq!(qs.len(), 1, "must catch 'decirme' bare");

        let qs = extract_loose("Contarme tu experiencia previa.");
        assert_eq!(qs.len(), 1, "must catch 'contarme' bare");
    }

    #[test]
    fn loose_catches_iteration_markers_es() {
        // User explicit: 'la primera pregunta' / 'la primer pregunta'.
        let qs = extract_loose("La primera pregunta es sobre Kubernetes.");
        assert_eq!(qs.len(), 1, "must catch 'la primera pregunta'");

        let qs = extract_loose("La primer pregunta tiene que ver con el deploy.");
        assert_eq!(qs.len(), 1, "must catch 'la primer pregunta' (apocope)");

        let qs = extract_loose("Siguiente pregunta sobre tu stack.");
        assert_eq!(qs.len(), 1, "must catch 'siguiente pregunta'");

        let qs = extract_loose("Otra pregunta más sobre eso.");
        assert_eq!(qs.len(), 1, "must catch 'otra pregunta'");
    }

    #[test]
    fn loose_catches_iteration_markers_en() {
        let qs = extract_loose("My first question is about scaling.");
        assert_eq!(qs.len(), 1, "must catch 'my first question'");

        let qs = extract_loose("Next question for you.");
        assert_eq!(qs.len(), 1, "must catch 'next question'");

        let qs = extract_loose("Moving on to deployment strategy.");
        assert_eq!(qs.len(), 1, "must catch 'moving on'");
    }

    #[test]
    fn loose_catches_voseo_informal_openers() {
        let qs = extract_loose("Te tiro una sobre arquitectura.");
        assert_eq!(qs.len(), 1, "must catch 'te tiro una'");

        let qs = extract_loose("Acá va una pregunta complicada.");
        assert_eq!(qs.len(), 1, "must catch 'acá va una'");

        let qs = extract_loose("Tengo una preguntita rápida.");
        assert_eq!(qs.len(), 1, "must catch 'una preguntita'");
    }

    #[test]
    fn loose_catches_negative_contractions_en() {
        let qs = extract_loose("Isn't it strange that nobody mentioned it.");
        assert_eq!(qs.len(), 1, "must catch 'isn't it'");

        let qs = extract_loose("Don't you think that's overkill.");
        assert_eq!(qs.len(), 1, "must catch 'don't you'");
    }
}
