<!-- translated-from: PRIVACY.md 695cda209dc4 -->
# Politique de confidentialité

_Dernière mise à jour : 22 décembre 2026_

> Ceci est une traduction. Seule la [version anglaise](https://github.com/hanneshapke/cedar/blob/main/PRIVACY.md) fait foi.

**cedar ne collecte aucune donnée. Point.**

Cela vaut pour le serveur cedar et pour chaque application cedar : iOS, Android, ordinateur et le chat web.

Le seul endroit où nous conservons des données sur des personnes ne fait pas partie de cedar : le programme de partage sur le site web de cedar, auquel vous ne participez qu'en vous y connectant. Il est décrit plus bas, sous *Le programme de partage sur le site web*.

## Ce que cela signifie

- Nous ne collectons, ne stockons, ne vendons ni ne partageons aucune donnée personnelle.
- Il n'y a ni statistiques d'audience, ni télémétrie, ni rapports de plantage, ni publicité, ni pistage d'aucune sorte.
- Vous n'avez pas de compte chez nous, et il n'existe pas de service cloud cedar. Nous n'exploitons aucun serveur par lequel passent vos données.

## Où vont vos données

cedar est auto-hébergé. Les applications ne communiquent qu'avec le serveur cedar que **vous** exploitez et auquel vous les associez. Vos conversations, exécutions, fichiers et réglages restent sur ce serveur et sur vos propres appareils. Nous ne les voyons jamais.

Pour savoir si une nouvelle version est sortie, l'application Mac et Windows et le chat web interrogent GitHub, où sont publiées les versions de cedar, toutes les quelques heures. La requête contient la version installée et rien sur vous ni sur vos conversations ; GitHub la voit comme n'importe quelle visite d'une page publique. La page de configuration (ordinateur) ou `CHAT_UPDATE_CHECK=off` (serveur de chat) la désactive.

Uniquement lorsque vous cliquez sur *Configurer Docker pour moi* ou *Configurer Tailscale pour moi*, l'application Mac et Windows télécharge le programme d'installation de ce logiciel auprès de son éditeur (Docker Desktop depuis desktop.docker.com, Tailscale depuis pkgs.tailscale.com) et l'installe. Comme tout téléchargement, la requête ne contient rien sur vous ni sur vos conversations. `scripts/cedar-stack.sh` fait de même sous Linux (get.docker.com, tailscale.com) lorsque vous répondez oui. Docker et Tailscale sont ensuite régis par leurs propres politiques de confidentialité.

La parole n'est transcrite qu'une fois que quelqu'un a choisi, dans les réglages, où. *Sur cet ordinateur* télécharge le programme et le modèle qui transcrivent la parole (sherpa-onnx depuis PyPI, Parakeet depuis Hugging Face) ; comme pour tout téléchargement, la requête ne contient rien sur vous ni sur vos conversations. Ce que vous dictez, et tout enregistrement que vous joignez pour que l'agent le transcrive, est alors transcrit sur votre propre serveur cedar, et aucun ne le quitte. *Un fournisseur* est une entreprise que vous indiquez et chez qui vous avez un compte : cedar envoie alors à ce fournisseur le son de ce que vous dictez et des enregistrements que l'agent transcrit, et rien d'autre, ni le reste de votre conversation, ni vos fichiers, ni votre mémoire. Ce que le fournisseur fait du son relève de sa propre politique de confidentialité, pas de la nôtre. Les discussions privées n'ont pas de micro, et l'agent n'y transcrit aucun enregistrement, tant qu'un fournisseur est choisi. Les enregistrements dictés sont supprimés dès qu'ils sont transcrits.

Un texte n'est lu à voix haute qu'une fois que quelqu'un a choisi, dans les réglages, où. *Sur cet ordinateur* télécharge le programme et le modèle qui le font (sherpa-onnx depuis PyPI, Supertonic 3 depuis Hugging Face), là encore un téléchargement qui ne contient rien sur vous ; le texte et le son restent alors sur votre serveur cedar. *Un fournisseur* est une entreprise que vous indiquez et chez qui vous avez un compte : lorsque l'agent fait lire un texte, ou que vous vous faites lire une réponse, cedar envoie à ce fournisseur le texte à lire et rien d'autre, ni le reste de votre conversation, ni vos fichiers, ni votre mémoire. Ce que le fournisseur fait du texte relève de sa propre politique de confidentialité, pas de nous. Les conversations privées ne lisent rien à voix haute tant qu'un fournisseur est choisi.

Les images ne sont créées qu'une fois que quelqu'un a choisi, dans les réglages, où. *Sur cet ordinateur* télécharge le programme et le modèle qui les créent (stable-diffusion.cpp depuis GitHub, Z-Image Turbo depuis Hugging Face), là encore un téléchargement qui ne contient rien sur vous ; les descriptions et les images restent alors sur votre serveur cedar. *Un fournisseur* est une entreprise que vous indiquez et chez qui vous avez un compte : lorsque l'agent crée une image, cedar envoie à ce fournisseur la description de l'image et rien d'autre, ni votre conversation, ni vos fichiers, ni votre mémoire. Ce que le fournisseur fait de la description relève de sa propre politique de confidentialité, pas de nous. Les conversations privées ne créent pas d'images tant qu'un fournisseur est choisi.

Tout ce à quoi vous choisissez de connecter cedar (par exemple votre serveur LLM, ou un outil tiers que vous installez depuis le registre de la communauté) est régi par la politique de confidentialité de ce service, et non par la nôtre.

Vous pouvez voir ce que cela représente. Votre serveur cedar tient la liste de chaque requête qu'il envoie pour vous à un service extérieur : quel outil l'a envoyée, à quel service, ce qui a été envoyé et ce qui est revenu. Réglages → Requêtes externes l'affiche dans le chat web, l'app Mac et Windows et les apps iPhone et Android, et désactive un outil dont vous ne voulez pas qu'il envoie quoi que ce soit. Les mots de passe et les clés sont omis de la liste, les contenus longs sont coupés, les entrées sont supprimées après 30 jours, et vous pouvez la vider à tout moment. La liste reste sur votre serveur, comme tout le reste. Elle ne comprend pas les requêtes vers l'ordinateur où tourne cedar (un modèle qui y tourne), ni ce que le code exécuté par l'agent dans son bac à sable ou les pages ouvertes dans son navigateur chargent d'eux-mêmes.

## Mémoire

cedar peut retenir des informations sur vous d'une conversation à l'autre, comme votre nom, vos préférences ou un projet sur lequel vous travaillez, pour que vous n'ayez pas à les répéter. **Vous gardez le contrôle de votre mémoire, et elle n'est jamais partagée avec un tiers.**

- Votre mémoire est stockée uniquement dans la base de données du serveur cedar que **vous** exploitez. Nous ne la voyons jamais, et cedar ne l'envoie jamais ni à nous ni à qui que ce soit.
- Le seul endroit où elle va est le serveur LLM que vous avez configuré, dans le cadre de chaque requête, comme le reste de votre conversation. S'il s'agit d'un fournisseur de modèles hébergés plutôt que de votre propre serveur, sa politique de confidentialité s'applique à ce qu'il reçoit.
- cedar conserve les faits, préférences et instructions permanentes que vous avez exprimés, chacun avec les mots dont il est tiré, une note sur le sujet de chaque conversation, les façons de travailler qui ont bien fonctionné, et un court profil de vous. Un fait n'est conservé que s'il cite vos propres mots dans la conversation, jamais ce qu'a dit un outil, une page web, un e-mail ou un document, et un texte qui ressemble à un mot de passe, une clé ou un numéro de carte, de compte ou d'identité officiel est refusé.
- Vous pouvez tout voir, la conversation dont provient chaque souvenir, quand il a été utilisé pour la dernière fois et comment il a évolué, et modifier, épingler, archiver ou supprimer un souvenir ou l'ensemble à tout moment dans Réglages → Mémoire (chat web et ordinateur ; les applications iOS et Android affichent la liste et suppriment) ou via l'API de cedar (`/v1/memory`). La trace d'une exécution indique exactement quels souvenirs lui ont été montrés.
- Un souvenir supprimé est retiré immédiatement de la base de données, avec son historique, et n'est plus utilisé, dès votre prochain message. Un souvenir archivé n'apparaît plus dans aucun prompt et reste jusqu'à ce que vous le supprimiez.
- Vous pouvez désactiver la mémoire dans Réglages → Outils → Mémoire, et la personne qui exploite le serveur peut la désactiver complètement (`MEMORY=off`).

## Contribuer une conversation (sur demande)

cedar peut vous permettre de *donner* une conversation à un corpus partagé servant à entraîner des modèles d'agents à poids ouverts. Il s'agit d'une proposition en cours (voir `docs/design/contributions.md`) ; ce qui existe aujourd'hui est décrit ici pour que la première phrase de cette politique reste vraie à mesure que la fonction se construit.

- **Rien n'est envoyé si vous ne l'envoyez pas.** Votre serveur cedar-chat connaît un corpus, celui du projet, sauf si la personne qui l'exploite en a indiqué un autre ou a désactivé la fonction (`CHAT_CONTRIBUTIONS_URL`) ; le connaître n'envoie rien. Vous choisissez une fois, dans Réglages → Contribuer, si vous contribuez, sous quelle licence et si vous utilisez un pseudonyme aléatoire. Ensuite, chaque contribution est une conversation, choisie par vous, après une page qui montre exactement ce qui va quitter votre serveur. Il n'y a pas d'option « tout partager », pas de collecte en arrière-plan et pas de rappels.
- **Ce que contient une contribution.** Vos prompts, les réponses et appels d'outils de l'agent, le prompt système et les définitions d'outils avec lesquels il a fonctionné, la façon dont l'exécution s'est terminée et le résultat que vous avez signalé. Avant que vous ne la voyiez, cedar-chat retire le contenu et le nom des pièces jointes, votre liste de souvenirs, les identifiants d'exécution et de clé, les horodatages (en gardant le jour) et votre région (en gardant la langue), et remplace les adresses e-mail, numéros de téléphone et de compte, adresses IP, clés et noms de dossiers personnels par des substituts inventés de même forme (une adresse chez example.com, un numéro en 555, une adresse IP de documentation, un nom inventé), le même substitut pour la même valeur dans cette conversation, jamais dérivé de la valeur. La contribution indique quelles valeurs sont des substituts. Les conversations qui ont utilisé votre Gmail ou votre agenda, ou un outil de santé, ne peuvent pas être contribuées du tout.
- **Le masquage se fait au mieux.** L'analyse repère ce qui a une forme reconnaissable. Un fait énoncé avec vos propres mots n'est pas repéré ; la page de relecture sert à le vérifier, et elle vous permet de masquer davantage et de rétablir ce que l'analyse a mal identifié.
- **Aucune identité.** Une contribution ne porte aucun compte, e-mail, clé, appareil ni adresse vous appartenant. Son pseudonyme, si vous en avez choisi un, est un identifiant aléatoire généré sur votre serveur, que vous pouvez renouveler ou abandonner. L'exploitant du corpus voit la connexion comme n'importe quel serveur web et s'engage, dans sa propre politique, à ne pas conserver de journaux de requêtes.
- **Vous pouvez retirer une contribution.** Votre serveur conserve un reçu pour chaque contribution, avec un jeton que lui seul connaît, et Réglages → Contribuer vous permet d'en retirer une. Une contribution retirée est supprimée de la file d'entrée du corpus et exclue de toute publication ultérieure ; une publication déjà diffusée est un instantané immuable et ne peut pas être reprise à ceux qui l'ont téléchargée.
- **Licence.** Vous placez ce que vous avez écrit sous la licence que vous avez choisie (CC0 ou CC BY 4.0). Les réponses de l'agent sont la sortie du modèle que votre serveur a exécuté ; le corpus ne publie que les modèles dont les conditions le permettent.

## Le programme de partage sur le site web (sur demande)

Le site web de cedar comporte une page où vous pouvez donner une étoile à cedar sur GitHub ou publier un message à son sujet, recevoir pour cela du crédit d'inférence chez Doubleword (un fournisseur de modèles) et inviter des amis. Elle est distincte de cedar lui-même : le serveur cedar et les applications ne la contactent jamais, et rien de vos conversations ne lui parvient. Elle ne conserve des données que sur les personnes qui se connectent sur cette page et les amis qu'elles nomment, ainsi que, pour vérifier les étoiles, une copie de la liste publique de GitHub des personnes qui ont donné une étoile à cedar (numéro de compte et date), remplacée à chaque vérification.

- **Ce qu'elle conserve à votre sujet.** Le numéro et le nom de votre compte GitHub, la date de sa création, et s'il était assez ancien et utilisé pour participer (ses dépôts et ses abonnés sont comptés une fois pour cela, et ces nombres ne sont pas conservés). Si vous indiquez un message : votre nom sur X et le numéro du message. Si votre étoile et votre message sont toujours là. Qui vous a invité et qui vous avez invité, le crédit que vous avez reçu, et les liens de réclamation créés pour lui, chiffrés jusqu'à ce qu'ils soient réclamés ou repris.
- **Les amis que vous nommez.** Si vous réservez une place à un ami par son nom GitHub, le numéro et le nom de son compte GitHub sont conservés avec les vôtres avant qu'il ait rejoint le programme. Le retirer de votre liste supprime cela.
- **Ce qu'elle ne conserve pas.** Aucune adresse e-mail et aucun mot de passe. Aucun accès à votre compte GitHub : la connexion ne demande aucune autorisation à GitHub, et le jeton que GitHub délivre est utilisé une fois, pour lire qui vous êtes, puis jeté. Aucune adresse IP et aucun journal des requêtes ; la limite de requêtes par adresse est comptée en mémoire, pendant une minute.
- **Dans votre navigateur.** La page garde votre session et, jusqu'à votre connexion, le code de la personne dont le lien vous a amené, dans le stockage de votre navigateur pour le site. La connexion dépose un cookie pendant dix minutes. Il n'y a ni mesure d'audience ni suivi.
- **Qui d'autre intervient.** GitHub, pour vous connecter et pour voir si votre étoile est là, ce qui est public. X, qui est interrogé sur le message que vous avez indiqué, comme n'importe qui pourrait le faire. Doubleword, qui émet un bon pour chaque crédit que vous gagnez ; aucun compte n'y est créé pour vous et rien vous concernant ne lui est envoyé. Vous réclamez un bon avec un lien vers votre propre compte Doubleword, selon la politique de confidentialité de Doubleword, et ce que vous faites du crédit ne nous est pas visible. Le service lui-même fonctionne sur un serveur que le projet loue chez Google Cloud. Rien n'est vendu, et rien n'est partagé au-delà de cela.
- **Combien de temps, et comment en sortir.** L'enregistrement est conservé tant que le programme dure. Vous pouvez le supprimer à tout moment sur la page de partage, avec *Supprimer mes données* : les liens que vous n'avez pas réclamés sont repris, le crédit réclamé reste sur votre compte Doubleword, et tout ce qui précède disparaît, y compris votre place sur la liste d'autres personnes. Sont conservées deux empreintes, calculées avec une clé secrète à partir de votre numéro de compte GitHub et de votre nom X, qui ne contiennent ni l'un ni l'autre, ainsi que le montant que vous aviez réclamé : elles empêchent les mêmes comptes de gagner à nouveau et gardent le budget juste. Ce compte GitHub ne peut pas revenir. Si vous ne pouvez plus vous connecter, ouvrez une issue à l'adresse indiquée sous Contact, ou joignez le mainteneur par son profil GitHub.

## Autorisations de l'appareil

Les applications demandent quelques autorisations, utilisées uniquement sur votre appareil et uniquement pour ce qui suit :

- **Appareil photo** – pour scanner le code QR qui associe l'application à votre serveur cedar, et pour prendre une photo lorsque vous choisissez *Prendre une photo* afin d'en joindre une à un message. Les images du scanner ne sont jamais stockées ni envoyées nulle part ; une photo que vous prenez va uniquement à votre propre serveur cedar, avec le message, et n'est pas enregistrée dans votre photothèque.
- **Réseau local / Internet** – pour joindre votre propre serveur cedar.
- **Microphone** (application Mac et Windows, chat web) – uniquement si la saisie vocale est activée et que vous appuyez sur le bouton du microphone, pour enregistrer ce que vous dictez. L'enregistrement va à votre propre serveur cedar, et au fournisseur vocal si un fournisseur a été choisi dans les réglages, par morceaux pendant que vous parlez et une fois en entier quand vous arrêtez, et est supprimé dès qu'il est transcrit.
- **Notifications** (Android) – pour vous prévenir quand une exécution est terminée.

## Enfants

Comme nous ne collectons aucune donnée, nous n'en collectons pas non plus auprès des enfants. Le programme de partage nécessite un compte GitHub, que GitHub n'accorde qu'aux personnes de 13 ans et plus.

## Modifications

Si cette politique change un jour, la nouvelle version sera publiée dans le fichier PRIVACY.md du dépôt.

## Contact

Des questions ? Ouvrez une issue sur https://github.com/hanneshapke/cedar/issues.
