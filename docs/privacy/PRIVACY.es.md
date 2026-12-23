<!-- translated-from: PRIVACY.md 695cda209dc4 -->
# Política de privacidad

_Última actualización: 22 de diciembre de 2026_

> Esta es una traducción. La versión que rige es la [versión en inglés](https://github.com/hanneshapke/cedar/blob/main/PRIVACY.md).

**cedar no recopila ningún dato. Punto.**

Esto se aplica al servidor de cedar y a cada app de cedar: iOS, Android, escritorio y el chat web.

El único lugar donde sí guardamos datos sobre personas no es parte de cedar: el programa para compartir en el sitio web de cedar, al que te unes solo si inicias sesión ahí. Se describe más abajo, en *El programa para compartir en el sitio web*.

## Qué significa

- No recopilamos, almacenamos, vendemos ni compartimos ningún dato personal.
- No hay analíticas, ni telemetría, ni informes de errores, ni anuncios, ni rastreo de ningún tipo.
- No tienes una cuenta con nosotros, y no existe un servicio en la nube de cedar. No operamos ningún servidor por el que pasen tus datos.

## Adónde van tus datos

cedar se aloja por cuenta propia. Las apps hablan solo con el servidor de cedar que **tú** ejecutas y con el que las vinculas. Tus conversaciones, ejecuciones, archivos y configuración se quedan en ese servidor y en tus propios dispositivos. Nunca los vemos.

Para saber si hay una versión nueva, la app de Mac y Windows y el chat web le preguntan a GitHub, donde se publican las versiones de cedar, cada pocas horas. La solicitud lleva la versión instalada y nada sobre ti ni sobre tus conversaciones; GitHub la ve como cualquier visita a una página pública. La página de configuración (escritorio) o `CHAT_UPDATE_CHECK=off` (servidor de chat) la desactiva.

Solo cuando haces clic en *Configurar Docker automáticamente* o *Configurar Tailscale automáticamente*, la app de Mac y Windows descarga el instalador de ese programa desde su fabricante (Docker Desktop desde desktop.docker.com, Tailscale desde pkgs.tailscale.com) y lo instala. Como cualquier descarga, la solicitud no lleva nada sobre ti ni sobre tus conversaciones. `scripts/cedar-stack.sh` hace lo mismo en Linux (get.docker.com, tailscale.com) cuando respondes que sí. Docker y Tailscale se rigen entonces por sus propias políticas de privacidad.

Lo hablado solo se transcribe cuando alguien elige, en los ajustes, dónde. *En esta computadora* descarga el programa y el modelo que transcriben lo hablado (sherpa-onnx desde PyPI, Parakeet desde Hugging Face); como en cualquier descarga, la solicitud no lleva nada sobre ti ni sobre tus conversaciones. Lo que dictas, y cualquier grabación que adjuntes para que el agente la transcriba, se transcribe entonces en tu propio servidor de cedar, y ninguna sale de él. *Un proveedor* es una empresa que indicas y en la que tienes una cuenta: cedar envía entonces a ese proveedor el sonido de lo que dictas y de las grabaciones que transcribe el agente, y nada más, ni el resto de tu conversación, ni tus archivos ni tu memoria. Lo que el proveedor haga con el sonido se rige por su propia política de privacidad, no por la nuestra. Los chats privados no tienen micrófono, y el agente no transcribe grabaciones en ellos, mientras haya un proveedor elegido. Las grabaciones dictadas se borran en cuanto se transcriben.

El texto solo se lee en voz alta cuando alguien elige, en los ajustes, dónde. *En esta computadora* descarga el programa y el modelo que lo hacen (sherpa-onnx desde PyPI, Supertonic 3 desde Hugging Face), de nuevo una descarga que no lleva nada sobre ti; el texto y el audio se quedan entonces en tu servidor de cedar. *Un proveedor* es una empresa que tú indicas y en la que tienes cuenta: cuando el agente hace leer un texto, o tú pides que te lea una respuesta, cedar envía a ese proveedor el texto que se va a leer y nada más, ni el resto de tu conversación, ni tus archivos, ni tu memoria. Lo que el proveedor haga con el texto se rige por su propia política de privacidad, no por la nuestra. Los chats privados no leen nada en voz alta mientras haya un proveedor elegido.

Las imágenes solo se crean cuando alguien elige, en los ajustes, dónde. *En esta computadora* descarga el programa y el modelo que las crean (stable-diffusion.cpp desde GitHub, Z-Image Turbo desde Hugging Face), de nuevo una descarga que no lleva nada sobre ti; las descripciones y las imágenes se quedan entonces en tu servidor de cedar. *Un proveedor* es una empresa que tú indicas y en la que tienes cuenta: cuando el agente crea una imagen, cedar envía a ese proveedor la descripción de la imagen y nada más, ni tu conversación, ni tus archivos, ni tu memoria. Lo que el proveedor haga con la descripción se rige por su propia política de privacidad, no por la nuestra. Los chats privados no crean imágenes mientras haya un proveedor elegido.

Todo aquello con lo que decidas conectar cedar (por ejemplo, tu servidor de LLM o una herramienta de terceros que instales desde el registro de la comunidad) se rige por la política de privacidad de ese servicio, no por la nuestra.

Puedes ver en qué se traduce eso. Tu servidor cedar lleva una lista de cada solicitud que envía por ti a un servicio fuera de sí mismo: qué herramienta la envió, a qué servicio, qué se envió y qué volvió. Configuración → Solicitudes externas la muestra en el chat web, la app para Mac y Windows y las apps para iPhone y Android, y desactiva una herramienta que no quieras que envíe nada. Las contraseñas y las claves se omiten de la lista, el contenido largo se recorta, las entradas se eliminan después de 30 días y puedes vaciarla en cualquier momento. La lista se queda en tu servidor, como todo lo demás. No incluye las solicitudes a la computadora donde se ejecuta cedar (un modelo que se ejecuta allí), ni lo que el código que el agente ejecuta en su entorno aislado o las páginas abiertas en su navegador cargan por su cuenta.

## Memoria

cedar puede recordar datos sobre ti de una conversación a otra, como tu nombre, tus preferencias o un proyecto en el que trabajas, para que no tengas que repetirlos. **Tú mantienes el control de tu memoria, y nunca se comparte con terceros.**

- Tu memoria se guarda solo en la base de datos del servidor de cedar que **tú** ejecutas. Nunca la vemos, y cedar nunca nos la envía ni a nosotros ni a nadie más.
- El único lugar al que va es el servidor de LLM que configuraste, como parte de cada solicitud, igual que el resto de tu conversación. Si ese es un proveedor de modelos alojados en lugar de tu propio servidor, su política de privacidad se aplica a lo que recibe.
- cedar guarda los hechos, preferencias e instrucciones permanentes que expresaste, cada uno con las palabras tuyas de las que se tomó, una nota sobre de qué trató cada conversación, formas de trabajar que funcionaron bien y un perfil breve de ti. Un hecho solo se guarda cuando cita tus propias palabras de la conversación, nunca algo que dijo una herramienta, una página web, un correo o un documento, y se rechaza el texto que parece una contraseña, una clave o un número de tarjeta, de cuenta o de identificación oficial.
- Puedes verlo todo, la conversación de la que salió cada recuerdo, cuándo se usó por última vez y cómo cambió con el tiempo, y editar, fijar, archivar o eliminar un recuerdo o todos en cualquier momento en Configuración → Memoria (chat web y escritorio; las apps de iOS y Android muestran la lista y eliminan) o mediante la API de cedar (`/v1/memory`). La traza de una ejecución indica exactamente qué recuerdos se le mostraron.
- Un recuerdo eliminado se borra de la base de datos de inmediato, con su historial, y no se vuelve a usar, a partir de tu próximo mensaje. Uno archivado deja de aparecer en cualquier prompt y se queda hasta que lo elimines.
- Puedes desactivar la memoria en Configuración → Herramientas → Memoria, y quien ejecuta el servidor puede desactivarla por completo (`MEMORY=off`).

## Contribuir una conversación (opcional)

cedar puede permitirte *donar* una conversación a un corpus compartido que se usa para entrenar modelos de agentes de pesos abiertos. Es una propuesta en curso (consulta `docs/design/contributions.md`); lo que existe hoy se describe aquí para que la primera frase de esta política siga siendo cierta a medida que se construye.

- **Nada se envía si tú no lo envías.** Tu servidor de cedar-chat conoce un corpus, el del proyecto, salvo que quien lo ejecuta haya indicado otro o haya desactivado la función (`CHAT_CONTRIBUTIONS_URL`); conocerlo no envía nada. Eliges una vez, en Configuración → Contribuir, si quieres contribuir, una licencia y si usas un seudónimo aleatorio. Después, cada contribución es una conversación, elegida por ti, tras una página que muestra exactamente lo que saldrá de tu servidor. No hay un interruptor de «compartir todo», ni recopilación en segundo plano, ni recordatorios.
- **Qué contiene una contribución.** Tus prompts, las respuestas y llamadas a herramientas del agente, el prompt del sistema y las definiciones de herramientas con las que se ejecutó, cómo terminó la ejecución y el resultado que informaste. Antes de que la veas, cedar-chat quita el contenido y los nombres de los adjuntos, tu lista de recuerdos, los identificadores de ejecución y de clave, las marcas de tiempo (conserva el día) y tu región (conserva el idioma), y reemplaza correos, números de teléfono y de cuenta, direcciones IP, claves y nombres de carpetas personales por sustitutos inventados con la misma forma (una dirección en example.com, un número 555, una dirección IP de documentación, un nombre inventado), el mismo sustituto para el mismo valor dentro de esa conversación y nunca derivado del valor. La contribución indica qué valores son sustitutos. Las conversaciones que usaron tu Gmail o tu Calendar, o una herramienta de salud, no se pueden contribuir en absoluto.
- **La censura de datos se hace lo mejor posible.** El análisis detecta lo que tiene una forma reconocible. Un hecho dicho con tus propias palabras no se detecta; para eso está la página de revisión, que te permite ocultar más y restaurar lo que el análisis detectó por error.
- **Sin identidad.** Una contribución no lleva ninguna cuenta, correo, clave, dispositivo ni dirección tuya. Su seudónimo, si elegiste uno, es un identificador aleatorio generado en tu servidor que puedes cambiar o quitar. Quien opera el corpus ve la conexión como cualquier servidor web y se compromete en su propia política a no guardar registros de solicitudes.
- **Puedes retirarla.** Tu servidor guarda un recibo de cada contribución, con un token que solo él conoce, y Configuración → Contribuir te permite retirar una. Una contribución retirada se elimina de la entrada del corpus y queda fuera de cada publicación posterior; una publicación ya hecha es una instantánea inmutable y no se puede recuperar de quienes la descargaron.
- **Licencias.** Licencias lo que escribiste bajo la licencia que elegiste (CC0 o CC BY 4.0). Las respuestas del agente son la salida del modelo que ejecutó tu servidor; el corpus solo publica modelos cuyos términos lo permiten.

## El programa para compartir en el sitio web (opcional)

El sitio web de cedar tiene una página donde puedes darle una estrella a cedar en GitHub o publicar sobre él, recibir por ello crédito de inferencia en Doubleword (un proveedor de modelos) e invitar amigos. Está separada de cedar: el servidor de cedar y las apps nunca se comunican con ella, y nada de tus conversaciones llega a ella. Solo guarda datos de las personas que inician sesión en esa página y de los amigos que nombran, y, para comprobar las estrellas, una copia de la lista pública de GitHub de quién le dio una estrella a cedar (número de cuenta y fecha), que se reemplaza en cada comprobación.

- **Qué guarda sobre ti.** El número y el nombre de tu cuenta de GitHub, la fecha en que se creó, y si era lo bastante antigua y usada para participar (sus repositorios y seguidores se cuentan una vez para eso y las cifras no se guardan). Si le das una publicación: tu nombre en X y el número de la publicación. Si tu estrella y tu publicación siguen ahí. Quién te invitó y a quién invitaste, el crédito que recibiste, y los enlaces para canjearlo, cifrados hasta que se canjean o se retiran.
- **Amigos que nombras.** Si guardas un lugar para un amigo por su nombre de GitHub, el número y el nombre de su cuenta de GitHub se guardan con los tuyos antes de que se haya unido. Quitarlo de tu lista borra eso.
- **Qué no guarda.** Ninguna dirección de correo y ninguna contraseña. Ningún acceso a tu cuenta de GitHub: iniciar sesión no le pide ningún permiso a GitHub, y el token que GitHub emite se usa una vez, para leer quién eres, y luego se descarta. Ninguna dirección IP y ningún registro de solicitudes; el límite de solicitudes por dirección se cuenta en memoria, durante un minuto.
- **En tu navegador.** La página guarda tu sesión y, hasta que inicias sesión, el código de la persona cuyo enlace te trajo, en el almacenamiento de tu navegador para el sitio. Iniciar sesión pone una cookie durante diez minutos. No hay analíticas ni rastreo.
- **Quién más interviene.** GitHub, para iniciar tu sesión y ver si tu estrella está ahí, lo cual es público. X, a quien se le pregunta por la publicación que diste, como podría preguntar cualquiera. Doubleword, que emite un vale por cada crédito que ganas; allí no se crea ninguna cuenta para ti y no se le envía nada sobre ti. Canjeas un vale con un enlace en tu propia cuenta de Doubleword, bajo la política de privacidad de Doubleword, y no vemos lo que haces con el crédito. El servicio corre en un servidor que el proyecto alquila en Google Cloud. Nada se vende, y nada se comparte más allá de esto.
- **Cuánto tiempo, y cómo salir.** El registro se conserva mientras dure el programa. Puedes borrarlo cuando quieras en la página para compartir, con *Borrar mis datos*: los enlaces que no canjeaste se retiran, el crédito canjeado se queda en tu cuenta de Doubleword, y todo lo anterior desaparece, incluido tu lugar en la lista de otras personas. Se conservan dos huellas, calculadas con una clave secreta a partir de tu número de cuenta de GitHub y de tu nombre de X, que no contienen ninguno de los dos, y el importe que habías canjeado: impiden que las mismas cuentas vuelvan a ganar y mantienen el presupuesto correcto. Esa cuenta de GitHub no puede volver a unirse. Si ya no puedes iniciar sesión, abre un issue en la dirección que aparece en Contacto, o escribe al mantenedor a través de su perfil de GitHub.

## Permisos del dispositivo

Las apps piden algunos permisos, que se usan solo en tu dispositivo y solo para lo siguiente:

- **Cámara** – para escanear el código QR que vincula la app con tu servidor de cedar, y para tomar una foto cuando eliges *Tomar foto* para adjuntarla a un mensaje. Las imágenes del escáner nunca se guardan ni se envían a ningún lado; una foto que tomas va solo a tu propio servidor de cedar, con el mensaje, y no se guarda en tu fototeca.
- **Red local / internet** – para llegar a tu propio servidor de cedar.
- **Micrófono** (app para Mac y Windows, chat web) – solo si la entrada de voz está activada y pulsas el botón del micrófono, para grabar lo que dictas. La grabación va a tu propio servidor de cedar, y al proveedor de voz si se eligió uno en los ajustes, por partes mientras hablas y una vez entera cuando terminas, y se borra en cuanto se ha transcrito.
- **Notificaciones** (Android) – para avisarte cuando termina una ejecución.

## Menores

Como no recopilamos datos, tampoco recopilamos datos de menores. El programa para compartir requiere una cuenta de GitHub, que GitHub solo da a personas de 13 años o más.

## Cambios

Si esta política cambia alguna vez, la actualización se publicará en el archivo PRIVACY.md del repositorio.

## Contacto

¿Preguntas? Abre un issue en https://github.com/hanneshapke/cedar/issues.
