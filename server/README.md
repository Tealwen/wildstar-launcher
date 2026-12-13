# Relais CurseForge de l'onglet Add-ons

Le catalogue de l'onglet Add-ons vient de l'API CurseForge, qui demande une clé. Le launcher est public : il ne doit
pas contenir cette clé. `curseforge.php` la garde sur le serveur et ne relaie que trois requêtes, pour le seul jeu
WildStar : la recherche, l'état de quelques add-ons (pour les mises à jour) et le fichier principal d'un add-on.
Le zip lui-même est téléchargé par le launcher sur le CDN de CurseForge (`*.forgecdn.net`), qui contrôle sa taille
et son SHA-1.

## Mise en place

1. Demander une clé d'API sur <https://console.curseforge.com> (compte CurseForge, formulaire « API key »).
2. Déposer `curseforge.php` sur le serveur, à l'adresse que le launcher appelle :
   `https://launcher.phynaria.fr:8443/PhynariaLauncherV2/api/curseforge.php`
   (constante `CURSEFORGE_RELAY` dans `src/addons.rs`).
3. Donner la clé au script, d'une de ces deux façons :
   - variable d'environnement `CURSEFORGE_API_KEY` pour PHP (par exemple `fastcgi_param` dans nginx, ou `env[...]` dans
     le pool PHP-FPM) ;
   - ou un fichier d'une ligne, **hors du dossier servi par le serveur web**, au chemin `CF_KEY_FILE` défini en haut du
     script (par défaut `../../private/curseforge.key` à partir du dossier du script ; à adapter).
4. Vérifier : `https://…/curseforge.php?action=search&q=` doit renvoyer `{"mods":[…],"index":0,"total":…}`.

Prérequis : PHP 7.4 ou plus récent, avec l'extension `curl`. Les réponses de CurseForge sont gardées en cache dans le
dossier temporaire de PHP (`wildstar-launcher-cf`) : 10 min pour les recherches, 7 jours pour l'identifiant du jeu.

## Réponses

| Requête | Réponse |
|---|---|
| `?action=search&q=<texte>&index=<n>` | `{mods: [...], index, total}`, 50 add-ons par page, les plus populaires d'abord |
| `?action=mods&ids=1,2,3` (50 au plus) | `{mods: [...]}` |
| `?action=file&mod=<id>` | `{mod, file: {id, name, file_name, size, sha1, date, download_url}}` |
| erreur | code HTTP 4xx/5xx et `{error: "..."}` |

Un add-on : `{id, name, summary, authors, downloads, logo, url, updated, main_file_id, distribution}`.
`download_url` vaut `null` quand l'auteur n'autorise pas le téléchargement par des applications tierces : le
launcher propose alors d'ouvrir la page de l'add-on.

Pour essayer le launcher avec un autre relais (par exemple un relais local), lancer le launcher avec la variable
d'environnement `WILDSTAR_ADDONS_RELAY` = adresse complète du script.
