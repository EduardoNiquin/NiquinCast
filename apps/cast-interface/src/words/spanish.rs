//! What the interface says in Spanish.

use cast_core::trouble::Trouble;
use cast_identity::Rights;

use super::Words;

pub(super) const WORDS: Words = Words {
    computers: "Equipos",
    this_computer: "Este equipo",
    settings: "Ajustes",

    cancel: "Cancelar",
    forget: "Olvidar",
    yes_forget: "Sí, olvidar",
    no_keep: "No",
    name_if_any: "Nombre (opcional)",
    trouble,

    no_computers: "Todavía no hay equipos",
    how_to_add: "En el equipo que quieras ver, abre NiquinCast, entra en «Este equipo» y elige \
                 «Dejar entrar a alguien». Te dará una dirección y un código.",
    add_a_computer: "Añadir un equipo",
    connect: "Conectar",
    full_screen: "Pantalla completa",
    change: "Cambiar",
    of_computer: |what, name| format!("{what}: {name}"),
    is_open: "Abierto en su propia ventana",
    address: "Dirección",
    address_note: "La que muestra el otro equipo junto al código.",
    code: "Código",
    add: "Añadir",
    pairing: "Hablando con el otro equipo…",
    wrong_address: "Eso no es una dirección. Suele ser como 192.0.2.10.",
    wrong_code: "El código tiene ocho cifras.",
    save: "Guardar",
    forget_computer: |name| format!("¿Olvidar «{name}»?"),
    forget_computer_note: "Para volver a verlo necesitarás un código nuevo.",

    off: "Nadie puede entrar en este equipo",
    off_note: "Si lo permites, entrarán solo los equipos que tú hayas autorizado con un código.",
    allow: "Permitir el acceso",
    starting: "Preparando el acceso…",
    starting_note: "Puede que el escritorio te pregunte qué pantalla quieres compartir.",
    on: "Se puede entrar en este equipo",
    on_note: "Seguirá así aunque cierres esta ventana.",
    stop: "Dejar de permitirlo",
    stopping: "Cerrando el acceso…",
    own_address: "Dirección de este equipo",
    copy: "Copiar",
    only_here: "A esta dirección solo llega este mismo equipo. Cámbiala en Ajustes.",
    findable: "Desde otras redes se le encuentra por tu servidor.",
    not_findable: "Tu servidor no responde, así que no se encuentra a este equipo desde otras \
                   redes. Se seguirá intentando.",
    nobody_connected: "No hay nadie conectado.",
    connected: |name, may| match may {
        Rights::Watch => format!("{name} está viendo este equipo."),
        Rights::Control => format!("{name} está viendo y controlando este equipo."),
    },
    let_in: "Dejar entrar a alguien",
    let_in_to: "¿Qué podrá hacer?",
    may: |may| match may {
        Rights::Watch => "Solo ver",
        Rights::Control => "Ver y controlar",
    },
    control_note: "Quien controla usa el ratón y el teclado como si estuviera aquí delante.",
    show_code: "Mostrar el código",
    asking_for_code: "Pidiendo el código. Puede que el escritorio te pregunte si lo permites…",
    type_this_code: "Escribe esto en el otro equipo",
    time_left: |minutes, seconds| format!("Vale durante {minutes}:{seconds:02}"),
    take_code_back: "Retirar el código",
    paired: |name| format!("{name} ya puede entrar, y no volverá a necesitar un código."),
    code_unused: "Ese código ya no vale. Si hace falta, pide otro.",
    who_may_come_in: "Quién puede entrar",
    nobody_may: "Todavía nadie.",
    forget_client: |name| format!("¿Olvidar «{name}»?"),
    forget_client_note: "No podrá volver a entrar sin un código nuevo. Si está conectado, se le \
                         desconectará.",

    picture_and_sound: "Imagen y sonido",
    sound: "Enviar y oír el sonido",
    vsync: "Esperar a la pantalla en cada imagen",
    vsync_note: "Sin esto la imagen llega un poco antes, pero puede verse cortada.",
    connection: "Conexión",
    server: "Servidor que encuentra tus equipos (opcional)",
    server_note: "Con uno, los equipos ya emparejados se encuentran desde cualquier red. Escribe \
                  la línea que muestra cast-signal al arrancar, la misma en los dos. Además, \
                  preguntan su dirección a un servidor público.",
    wrong_server: "Esa no es la línea completa del servidor, así que todavía no cuenta. Es como \
                   find.example:443/ y otras 64 letras y cifras.",
    direct: "Buscar un camino directo",
    direct_note: "Por si la dirección da un rodeo, como en una VPN. Actívalo en los dos equipos. \
                  Pregunta a un servidor público qué dirección tiene este.",
    listen: "Dirección en la que escucha este equipo",
    listen_note: "0.0.0.0 es la red entera; 127.0.0.1, solo este equipo.",
    wrong_listen: "Eso no es una dirección de este equipo. Se sigue usando la anterior.",
    megabits: "Megabits por segundo, como mucho",
    megabits_note: "Lo que envía este equipo. Si la red da menos, envía menos.",
    wrong_megabits: "Tiene que ser un número entre 1 y 4294. Se sigue usando el anterior.",
    from_the_next_time: "Los cambios cuentan desde la próxima vez que conectes o permitas el \
                         acceso.",
    what_it_can_do: "Qué puede hacer este equipo",
    what_it_can_do_note: "Prueba lo que hace falta para ver otros equipos y para que vean este.",
    try_it: "Comprobar",
    try_it_again: "Comprobar otra vez",
    trying: "Comprobando… Tarda unos segundos.",
    as_client: "Para ver otros equipos",
    as_host: "Para que vean este",
    it_can: "Sí",
    it_cannot: "No",
    ability,
    log_is_in: |place| format!("Los detalles de lo que pasa se guardan en {place}"),
};

fn trouble(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Unreachable => {
            "No responde, o ya no es el mismo equipo. Mira que esté encendido, que permita el \
             acceso y que la dirección sea la suya."
        }
        Trouble::BadAddress => "No se encuentra ningún equipo con esa dirección.",
        Trouble::ServerUnreachable => {
            "No responde en su dirección, y tampoco responde el servidor que lo encuentra desde \
             otras redes. Mira que este equipo tenga Internet y que el servidor esté en marcha."
        }
        Trouble::AnotherServer => {
            "No responde en su dirección, y quien responde como tu servidor es otro. Copia otra \
             vez en Ajustes la línea que muestra tu servidor."
        }
        Trouble::NotFound => {
            "No se le encuentra. Tiene que estar encendido, permitir el acceso y tener el mismo \
             servidor en sus ajustes. Si es así, ya no conoce a este equipo: añádelo otra vez con \
             un código nuevo."
        }
        Trouble::NoPath => {
            "Está ahí, pero las redes entre los dos no dejan pasar la conexión. Prueba desde otra \
             red, o con una VPN en la que estén los dos."
        }
        Trouble::Unpaired => {
            "Ese equipo ya no conoce a este. Añádelo otra vez con un código nuevo."
        }
        Trouble::Busy => "Está atendiendo a otro. Prueba cuando haya terminado.",
        Trouble::HostHasNoScreen => {
            "No pudo mostrar su pantalla. Puede que allí haya que permitirlo en el escritorio."
        }
        Trouble::Replaced => "Te has conectado a él desde otra ventana, y sigue en esa.",
        Trouble::NotInviting => {
            "No tiene ningún código a la vista. Pide uno nuevo allí: cada uno vale para un equipo \
             y unos minutos."
        }
        Trouble::WrongCode => {
            "Ese no es su código. Míralo otra vez allí. Si lo escribiste bien, puede que haya \
             alguien entre los dos equipos."
        }
        Trouble::Unproven => {
            "Quien respondió no es el equipo que muestra el código. Puede que haya alguien entre \
             los dos."
        }
        Trouble::OtherIsOlder => "El otro equipo tiene una versión más antigua. Actualízala.",
        Trouble::ThisIsOlder => "Este equipo tiene una versión más antigua. Actualízala.",
        Trouble::NoCommonCodec => "Los dos equipos no comparten ningún formato de vídeo.",
        Trouble::Lost => "Se perdió la conexión.",
        Trouble::NoWindow => "No se pudo abrir la ventana para verlo.",
        Trouble::NoScreen => {
            "No se puede compartir la pantalla de este equipo. Si el escritorio te preguntó, \
             tienes que aceptar."
        }
        Trouble::NoControl => {
            "El escritorio no deja controlar este equipo. Si te preguntó, tienes que aceptar. \
             También puedes dejar solo ver."
        }
        Trouble::CannotListen => {
            "No se puede usar la dirección en la que escucha este equipo. Puede que la use otro \
             programa: prueba con otro puerto en Ajustes."
        }
        Trouble::Files => "No se pueden leer o guardar los archivos de NiquinCast.",
        Trouble::NotInstalled => {
            "Falta una parte de NiquinCast. Todos sus programas tienen que estar en la misma \
             carpeta."
        }
        Trouble::Crashed => "El programa se cerró de repente. Prueba otra vez.",
        Trouble::Other => "Algo salió mal. Los detalles están en el registro.",
    }
}

fn ability(what: &str) -> Option<&'static str> {
    Some(match what {
        "show the stream in a window" => "Mostrarlos en una ventana",
        "decode HEVC" => "Descomprimir vídeo HEVC",
        "decode H.264" => "Descomprimir vídeo H.264",
        "play sound" => "Oír su sonido",
        "capture the screen" => "Capturar la pantalla",
        "encode HEVC" => "Comprimir vídeo HEVC",
        "encode H.264" => "Comprimir vídeo H.264",
        "capture what is played" => "Capturar el sonido",
        "use the pointer and the keyboard" => "Usar el ratón y el teclado",
        "plug in gamepads" => "Conectar mandos de juego",
        _ => return None,
    })
}
