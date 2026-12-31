//! What the interface says in Spanish.

use cast_core::going::By;
use cast_identity::Rights;
use cast_local::login::Obstacle;
use cast_words::Language;

use super::{AbilityWords, Words};
use crate::model::screen::Place;

pub(super) const WORDS: Words = Words {
    computers: "Equipos",
    this_computer: "Este equipo",
    settings: "Ajustes",

    newer_version: |version| format!("Hay una versión nueva: NiquinCast {version}"),
    see_newer_version: "Verla en GitHub",

    cancel: "Cancelar",
    forget: "Olvidar",
    yes_forget: "Sí, olvidar",
    no_keep: "No",
    name_if_any: "Nombre (opcional)",
    trouble: Language::Spanish.words().trouble,

    goes_by: |way| match way {
        By::Address => "La conexión va por la dirección del equipo.",
        By::DirectPath => "La conexión va por un camino directo entre los dos equipos.",
        By::Server => "La conexión pasa por tu servidor.",
    },
    no_path: "Podría haber un camino más corto, pero el otro equipo tiene desactivado el camino \
              directo. Se activa allí, en Ajustes.",

    no_computers: "Todavía no hay equipos",
    how_to_add: "En el equipo que quieras ver, abre NiquinCast, entra en «Este equipo» y elige \
                 «Dejar entrar a alguien». Te dará una dirección y un código.",
    add_a_computer: "Añadir un equipo",
    connect: "Conectar",
    full_screen: "Pantalla completa",
    change: "Cambiar",
    of_computer: |what, name| format!("{what}: {name}"),
    is_open: "Abierto en su propia ventana",
    stream_lost: "Se perdió la conexión, y se está conectando otra vez.",
    picture_takes: |millis| format!("La imagen llega con unos {millis} ms de retraso."),
    address: "Dirección",
    address_note: "La que muestra el otro equipo junto al código. Desde otra red, el número que \
                   muestra para eso.",
    code: "Código",
    add: "Añadir",
    pairing: "Hablando con el otro equipo…",
    wrong_address: "Eso no es una dirección. Suele ser como 192.0.2.10.",
    needs_a_server: "Con un número así los equipos los encuentra tu servidor, y este no tiene. \
                     Escríbelo en Ajustes, el mismo que en el otro equipo.",
    wrong_code: "El código tiene ocho cifras.",
    save: "Guardar",
    found_through: |at| {
        format!(
            "Si no responde ahí, se busca a través de su servidor, {at}, que sabe entonces que lo \
             buscas."
        )
    },
    found_only_through: |at| {
        format!("Se busca a través de su servidor, {at}, que sabe entonces que lo buscas.")
    },
    address_taken: |name| {
        format!(
            "En esa dirección ya conoces a «{name}», que es otro equipo. Si ha cambiado, olvida \
             primero ese."
        )
    },
    may_here: "Qué puede hacer en este equipo",
    may_nothing: "Nada",
    may_here_note: "Los dos ya se conocen, así que no le hace falta un código. Para ver este desde \
                    allí, elige «Verlo desde aquí» en su página «Este equipo».",
    saving_cuts_off: "Ahora mismo está conectado a este equipo, y al guardar se corta su conexión. Si \
                      aún puede entrar, vuelve enseguida.",
    asking_for_leave: "Guardando. Puede que el escritorio te pregunte si lo permites…",
    address_known_note: "La que muestra el otro equipo en su página «Este equipo».",
    how_to_add_known: "Los dos ya se conocen, así que no te hace falta un código. En el otro equipo, \
                       ve a «Equipos», elige «Cambiar» junto a este y di qué puede hacer allí.",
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
    network_takes: |millis| format!("La red tarda unos {millis} ms en ir y volver."),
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
    elsewhere: |name| format!("Desde otra red, escribe {name} en lugar de la dirección."),
    take_code_back: "Retirar el código",
    paired: |name| format!("{name} ya puede entrar, y no volverá a necesitar un código."),
    code_unused: "Ese código ya no vale. Si hace falta, pide otro.",
    who_may_come_in: "Quién puede entrar",
    nobody_may: "Todavía nadie.",
    see_from_here: "Verlo desde aquí",
    forget_client: |name| format!("¿Olvidar «{name}»?"),
    forget_client_note: "No podrá volver a entrar sin un código nuevo. Si está conectado, se le \
                         desconectará.",
    screen: "Qué pantalla se ve",
    display: |number, place, (width, height)| {
        let place = match place {
            Place::Main => "la principal",
            Place::Left => "a la izquierda",
            Place::Right => "a la derecha",
            Place::Above => "encima",
            Place::Below => "debajo",
        };
        format!("{number}: {place}, {width} × {height}")
    },
    display_missing: "La que elegiste no está conectada. Mientras tanto se ve la principal.",
    display_note: "Quien controla este equipo puede pasar a la siguiente mientras está conectado, \
                   con Ctrl+Alt+Mayús+D.",
    screen_note: "Se ve la que elegiste cuando te lo preguntó el escritorio.",
    choose_screen: "Elegir otra",
    desktop_asks: "Elígela en la ventana que ha abierto tu escritorio.",
    screen_chosen: "Se verá la que has elegido desde la próxima vez que alguien se conecte.",
    screen_kept: "No has elegido ninguna, así que se sigue viendo la de antes.",
    screen_failed: "No se ha podido mostrar la que has elegido, así que se sigue viendo la de \
                    antes. Elige otra vez, o mira en el registro qué ha fallado.",
    nobody_here: "Cuando no haya nadie aquí delante",
    at_login: "Permitir el acceso al iniciar sesión",
    at_login_note: "Cuenta desde la próxima vez, con los ajustes que tengas entonces, y el icono \
                    lo indicará. Si nadie ha iniciado sesión en este equipo no se puede entrar, y \
                    en Windows tampoco con la pantalla bloqueada. Si el escritorio pregunta qué \
                    pantalla compartir, alguien tendrá que contestar aquí.",
    not_at_login,
    at_login_refused: "El sistema no lo ha cambiado.",
    keep_awake: "Que no se suspenda mientras se pueda entrar",
    keep_awake_note: "Con alguien conectado ya no se suspende por sí solo; con esto, tampoco \
                      mientras espera. La pantalla sí puede apagarse y bloquearse. Suspenderlo a \
                      mano o cerrar la tapa funciona como siempre, y con batería Windows puede \
                      suspenderlo igualmente.",

    picture_and_sound: "Imagen y sonido",
    sound: "Enviar y oír el sonido",
    vsync: "Esperar a la pantalla en cada imagen",
    vsync_note: "Sin esto la imagen llega un poco antes, pero puede verse cortada.",
    connection: "Conexión",
    server: "Servidor que encuentra tus equipos (opcional)",
    server_note: "Con uno, los equipos se encuentran desde cualquier red, también para añadirlos \
                  con un código. Escribe la línea que muestra cast-signal al arrancar. Quien \
                  entre con un código a partir de entonces la recibe de este equipo, y la usa \
                  solo para encontrarlo. En los demás, escribe la misma.",
    wrong_server: "Esa no es la línea completa del servidor, así que todavía no cuenta. Es como \
                   find.example:443/ y otras 64 letras y cifras.",
    server_of_another: |name, at| {
        format!(
            "«{name}» se encuentra a través de {at}, y este equipo no. Si también lo usa, tus \
             equipos podrán encontrarlo desde otras redes, y ese servidor sabrá cuándo deja entrar \
             y quién lo busca, y también a quién busca este."
        )
    },
    use_server: "Usarlo también aquí",
    direct: "Buscar un camino directo",
    direct_note: "Por si la conexión da un rodeo, como en una VPN. Hace falta en los dos equipos, y \
                  solo se busca con los que están lejos o encuentra tu servidor: entonces este \
                  pregunta a un servidor público qué dirección tiene, y se la dice al otro. Sin \
                  esto no hace ninguna de las dos cosas, y si tu servidor no transmite la imagen \
                  no hay conexión a través de él.",
    listen: "Dirección en la que escucha este equipo",
    listen_note: "0.0.0.0 es la red entera; 127.0.0.1, solo este equipo.",
    wrong_listen: "Eso no es una dirección de este equipo. Se sigue usando la anterior.",
    megabits: "Megabits por segundo, como mucho",
    megabits_note: "Lo que envía este equipo. Si la red da menos, envía menos.",
    wrong_megabits: "Tiene que ser un número entre 1 y 4294. Se sigue usando el anterior.",
    version: "Versión",
    own_version: |version| format!("Tienes NiquinCast {version}."),
    look_for_updates: "Avisar cuando haya una versión nueva",
    look_for_updates_note: "Una vez al día, como mucho, se pregunta a GitHub cuál es la última. \
                            GitHub ve la dirección de tu conexión, como cualquier página que \
                            visites, y que ahí se usa NiquinCast. No se le envía nada más, y no \
                            se instala nada.",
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

fn not_at_login(obstacle: Obstacle) -> &'static str {
    match obstacle {
        Obstacle::NoSystemd => {
            "Aquí no hay una sesión de systemd, que es lo que lo arrancaría. Puedes añadir \
             «niquincast --allow-access» a los programas que arranca tu escritorio."
        }
        Obstacle::NotInstalled => {
            "Solo se puede con NiquinCast instalado desde su paquete, que trae lo que hace falta."
        }
        Obstacle::SilentDesktop => {
            "Tu escritorio no le dice a systemd que ha empezado, así que no arrancaría nunca. \
             Puedes añadir «niquincast --allow-access» a los programas que arranca tu escritorio."
        }
        Obstacle::Forbidden => {
            "Este equipo no lo permite: así lo ha decidido quien lo administra. Desde NiquinCast \
             no se puede cambiar."
        }
        Obstacle::TurnedOff => {
            "Está desactivado en la lista de Windows. Se activa en el Administrador de tareas, en \
             «Aplicaciones de arranque»."
        }
    }
}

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
