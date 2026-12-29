//! What the interface says in Spanish.

use cast_identity::Rights;
use cast_words::Language;

use super::{AbilityWords, Words};

pub(super) const WORDS: Words = Words {
    computers: "Equipos",
    this_computer: "Este equipo",
    settings: "Ajustes",

    cancel: "Cancelar",
    forget: "Olvidar",
    yes_forget: "Sí, olvidar",
    no_keep: "No",
    name_if_any: "Nombre (opcional)",
    trouble: Language::Spanish.words().trouble,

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
    another_port_note: "NiquinCast puede usar otro. La dirección de este equipo cambiará, y quien \
                        se conecte por ella tendrá que volver a añadirlo.",
    another_port: "Usar otro puerto",
    try_again: "Probar otra vez",
    starting: "Preparando el acceso…",
    starting_note: "Puede que el escritorio te pregunte qué pantalla quieres compartir.",
    on: "Se puede entrar en este equipo",
    on_note: "Seguirá así aunque cierres esta ventana.",
    stop: "Dejar de permitirlo",
    stopping: "Cerrando el acceso…",
    other_settings: "El acceso sigue abierto con otros ajustes que los que tienes ahora.",
    cuts_off: "Al reiniciarlo se desconectará a quien esté conectado.",
    restart: "Reiniciarlo con los de ahora",
    own_address: "Dirección de este equipo",
    copy: "Copiar",
    only_here: "A esta dirección solo llega este mismo equipo. Cámbiala en Ajustes.",
    firewall: "El firewall de Windows no deja que nadie llegue a esa dirección. Un administrador \
               puede cambiarlo: hay que abrir PowerShell como administrador, pegar la orden y \
               pulsar Intro.",
    copy_command: "Copiar la orden",
    findable: "Desde otras redes se le encuentra por tu servidor.",
    not_findable: "Tu servidor no responde, así que no se encuentra a este equipo desde otras \
                   redes. Se seguirá intentando.",
    icon: "Un icono junto al reloj lo indica, y desde él también puedes dejar de permitirlo.",
    no_icon: "Tu escritorio no muestra ningún icono mientras se puede entrar. Una notificación \
              avisa cuando entra alguien.",
    nobody_connected: "No hay nadie conectado.",
    connected: Language::Spanish.words().host.connected,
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
    show_details: "Ver los detalles técnicos (en inglés)",
    log_is_in: |place| format!("Los detalles de lo que pasa se guardan en {place}"),
};

fn ability(what: &str) -> Option<AbilityWords> {
    let (name, without) = match what {
        "show the stream in a window" => (
            "Mostrarlos en una ventana",
            "Desde aquí no se puede ver ningún otro equipo.",
        ),
        "decode HEVC" => (
            "Descomprimir vídeo HEVC",
            "Se usa H.264 en su lugar. Sin ninguno de los dos, hace falta una red muy rápida.",
        ),
        "decode H.264" => (
            "Descomprimir vídeo H.264",
            "Se usa HEVC en su lugar. Sin ninguno de los dos, hace falta una red muy rápida.",
        ),
        "play sound" => ("Oír su sonido", "Los verás, pero no los oirás."),
        "capture the screen" => ("Capturar la pantalla", "Nadie puede ver este equipo."),
        "encode HEVC" => (
            "Comprimir vídeo HEVC",
            "Se usa H.264 en su lugar. Sin ninguno de los dos, hace falta una red muy rápida.",
        ),
        "encode H.264" => (
            "Comprimir vídeo H.264",
            "Se usa HEVC en su lugar. Sin ninguno de los dos, hace falta una red muy rápida.",
        ),
        "capture what is played" => (
            "Capturar el sonido",
            "Los demás verán este equipo, pero no lo oirán.",
        ),
        "use the pointer and the keyboard" => (
            "Usar el ratón y el teclado",
            "Los demás pueden ver este equipo, pero no controlarlo.",
        ),
        "plug in gamepads" => (
            "Conectar mandos de juego",
            "Los demás no pueden jugar aquí con un mando.",
        ),
        _ => return None,
    };
    Some(AbilityWords { name, without })
}
