//! What is said in Spanish.

use cast_core::trouble::Trouble;
use cast_identity::Rights;

use crate::{Host, Stages, Stream, Words};

pub(crate) const WORDS: Words = Words {
    trouble,
    stream: Stream {
        waiting: "Conectado. El otro equipo todavía no muestra su pantalla: puede que allí \
                  haya que permitirlo.",
        again: "Se perdió la conexión. Conectando otra vez, lo que puede tardar un poco.",
        way_out: "Ctrl+Alt+Mayús+Q cierra esta ventana.",
        stages: Stages {
            host: "equipo",
            path: "camino",
            queue: "espera",
            decode: "descompresión",
            show: "ventana",
            screen: "pantalla",
            desktop: "escritorio",
        },
        sound: "sonido",
        relayed: "por el servidor",
        direct_path: "por un camino directo",
        no_path: "el otro equipo tiene desactivado el camino directo",
    },
    host: Host {
        nobody: "Se puede entrar en este equipo. No hay nadie conectado.",
        connected: |name, may| match may {
            Rights::Watch => format!("{name} está viendo este equipo."),
            Rights::Control => format!("{name} está viendo y controlando este equipo."),
        },
        awake: "Otros pueden ver este equipo",
        open: "Abrir NiquinCast",
        stop: "Dejar de permitir el acceso",
    },
};

fn trouble(trouble: Trouble) -> &'static str {
    match trouble {
        Trouble::Unreachable => {
            "No responde. Mira que esté encendido, que permita el acceso y que la dirección sea la \
             suya."
        }
        Trouble::AnotherComputer => {
            "En su dirección responde otro equipo. Si es el mismo, instalado de nuevo, añádelo otra \
             vez con un código nuevo. Si no lo es, su dirección ha cambiado, o hay alguien entre \
             los dos."
        }
        Trouble::BadAddress => "No se encuentra ningún equipo con esa dirección.",
        Trouble::ServerUnreachable => {
            "No responde en su dirección, y tampoco responde el servidor que lo encuentra desde \
             otras redes. Mira que este equipo tenga Internet y que el servidor esté en marcha."
        }
        Trouble::AnotherServer => {
            "No responde en su dirección, y quien responde como tu servidor es otro. Copia otra \
             vez en Ajustes la línea que muestra tu servidor o, si te lo dio el otro equipo, añade \
             ese otra vez con un código nuevo."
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
            "El otro equipo no deja entrar a este. Permítelo allí, o añádelo otra vez con un \
             código nuevo."
        }
        Trouble::Busy => {
            "Ya hay otro equipo conectado, y solo puede haber uno a la vez. Prueba cuando ese haya \
             cerrado su ventana."
        }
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
            "No se puede compartir la pantalla de este equipo. La comprobación de Ajustes quizá \
             diga por qué."
        }
        Trouble::ScreenRefused => {
            "El escritorio preguntó qué pantalla compartir y no se eligió ninguna. Prueba otra \
             vez y elige una."
        }
        Trouble::NoControl => {
            "El escritorio no deja controlar este equipo. Si te preguntó, tienes que aceptar. \
             También puedes dejar solo ver."
        }
        Trouble::PortTaken => {
            "Otro programa tiene ocupado el puerto en el que escucha este equipo."
        }
        Trouble::PortKept => {
            "El sistema se reserva el puerto en el que escucha este equipo, aunque quizá no lo \
             tenga ningún programa."
        }
        Trouble::PathOffHere => {
            "Está ahí, pero tu servidor no transmite la imagen y este equipo tiene desactivado el \
             camino directo, que es la única otra forma. Actívalo en Ajustes."
        }
        Trouble::PathOffThere => {
            "Está ahí, pero tu servidor no transmite la imagen y el otro equipo tiene desactivado \
             el camino directo, que es la única otra forma. Actívalo allí, en Ajustes."
        }
        Trouble::NoSuchName => {
            "Ningún equipo de tu servidor muestra ahora ese número. Con cada código hay otro."
        }
        Trouble::RightsChanged => {
            "Allí ha cambiado lo que puede hacer este equipo. Para eso tiene que conectarse otra vez."
        }
        Trouble::CannotListen => {
            "La dirección en la que escucha este equipo no es suya. Cámbiala en Ajustes."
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
