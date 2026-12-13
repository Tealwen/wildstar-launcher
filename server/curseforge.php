<?php
/**
 * Relais CurseForge du WildStar Launcher.
 *
 * Le launcher est public : il ne peut pas contenir la clé de l'API CurseForge. Ce script, posé sur le serveur,
 * garde la clé et ne relaie que ce dont l'onglet Add-ons a besoin, pour le seul jeu WildStar :
 *
 *   ?action=search&q=<texte>&index=<n>   add-ons WildStar, les plus populaires d'abord (50 par page)
 *   ?action=mods&ids=<id,id,…>           état de quelques add-ons (au plus 50), pour les mises à jour
 *   ?action=file&mod=<id>                fichier principal d'un add-on : nom, taille, SHA-1, lien de téléchargement
 *
 * Le fichier lui-même n'est pas relayé : le launcher le télécharge sur le CDN de CurseForge (forgecdn.net) et
 * contrôle sa taille et son SHA-1.
 *
 * Clé : variable d'environnement CURSEFORGE_API_KEY, sinon le fichier CF_KEY_FILE ci-dessous (une seule ligne).
 * Mettre ce fichier HORS du dossier servi par le serveur web. Clé à demander sur https://console.curseforge.com.
 */

const CF_KEY_FILE = __DIR__ . '/../../private/curseforge.key';
const CF_API = 'https://api.curseforge.com';
const CACHE_DIR_NAME = 'wildstar-launcher-cf';
const PAGE_SIZE = 50;

header('Content-Type: application/json; charset=utf-8');
header('X-Content-Type-Options: nosniff');

function reply(int $code, $body): void
{
    http_response_code($code);
    echo json_encode($body, JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES);
    exit;
}

function fail(int $code, string $message): void
{
    reply($code, ['error' => $message]);
}

function api_key(): string
{
    $key = getenv('CURSEFORGE_API_KEY');
    if (!$key && is_readable(CF_KEY_FILE)) {
        $key = trim((string) file_get_contents(CF_KEY_FILE));
    }
    if (!$key) {
        fail(503, 'Clé CurseForge absente sur le serveur.');
    }
    return $key;
}

/** Appel à l'API CurseForge, avec un cache disque de $ttl secondes. */
function cf(string $method, string $path, ?array $body, int $ttl): array
{
    $dir = sys_get_temp_dir() . '/' . CACHE_DIR_NAME;
    if (!is_dir($dir)) {
        @mkdir($dir, 0700, true);
    }
    $file = $dir . '/' . sha1($method . ' ' . $path . ' ' . json_encode($body)) . '.json';
    if ($ttl > 0 && is_file($file) && time() - filemtime($file) < $ttl) {
        $cached = json_decode((string) file_get_contents($file), true);
        if (is_array($cached)) {
            return $cached;
        }
    }
    $ch = curl_init(CF_API . $path);
    $headers = ['Accept: application/json', 'x-api-key: ' . api_key()];
    if ($body !== null) {
        $headers[] = 'Content-Type: application/json';
        curl_setopt($ch, CURLOPT_POSTFIELDS, json_encode($body));
    }
    curl_setopt_array($ch, [
        CURLOPT_CUSTOMREQUEST => $method,
        CURLOPT_HTTPHEADER => $headers,
        CURLOPT_RETURNTRANSFER => true,
        CURLOPT_CONNECTTIMEOUT => 10,
        CURLOPT_TIMEOUT => 20,
    ]);
    $raw = curl_exec($ch);
    $status = (int) curl_getinfo($ch, CURLINFO_RESPONSE_CODE);
    curl_close($ch);
    if ($raw === false || $status < 200 || $status >= 300) {
        fail(502, 'CurseForge a répondu ' . ($status ?: 'rien') . '.');
    }
    $data = json_decode($raw, true);
    if (!is_array($data)) {
        fail(502, 'Réponse de CurseForge illisible.');
    }
    if ($ttl > 0) {
        @file_put_contents($file, $raw, LOCK_EX);
    }
    return $data;
}

/** Identifiant CurseForge du jeu WildStar, trouvé par son slug. */
function wildstar_id(): int
{
    for ($index = 0; $index < 1000; $index += 50) {
        $page = cf('GET', '/v1/games?index=' . $index . '&pageSize=50', null, 7 * 86400);
        foreach ($page['data'] ?? [] as $game) {
            if (($game['slug'] ?? '') === 'wildstar') {
                return (int) $game['id'];
            }
        }
        if (count($page['data'] ?? []) < 50) {
            break;
        }
    }
    fail(502, 'WildStar introuvable sur CurseForge.');
}

function slim_mod(array $m, int $game): ?array
{
    if ((int) ($m['gameId'] ?? 0) !== $game) {
        return null;
    }
    return [
        'id' => (int) $m['id'],
        'name' => (string) ($m['name'] ?? ''),
        'summary' => (string) ($m['summary'] ?? ''),
        'authors' => array_values(array_map(fn($a) => (string) ($a['name'] ?? ''), $m['authors'] ?? [])),
        'downloads' => (int) ($m['downloadCount'] ?? 0),
        'logo' => $m['logo']['thumbnailUrl'] ?? null,
        'url' => $m['links']['websiteUrl'] ?? null,
        'updated' => $m['dateModified'] ?? null,
        'main_file_id' => (int) ($m['mainFileId'] ?? 0),
        // null = non précisé par CurseForge : le lien de téléchargement dira si c'est permis.
        'distribution' => $m['allowModDistribution'] ?? null,
    ];
}

$action = $_GET['action'] ?? '';
$game = wildstar_id();

switch ($action) {
    case 'search':
        $q = trim((string) ($_GET['q'] ?? ''));
        if (strlen($q) > 200) {
            fail(400, 'Recherche trop longue.');
        }
        $index = max(0, min(9950, (int) ($_GET['index'] ?? 0)));
        $query = http_build_query([
            'gameId' => $game,
            'searchFilter' => $q,
            'sortField' => 2, // popularité
            'sortOrder' => 'desc',
            'index' => $index,
            'pageSize' => PAGE_SIZE,
        ]);
        $page = cf('GET', '/v1/mods/search?' . $query, null, 600);
        $mods = array_values(array_filter(array_map(fn($m) => slim_mod($m, $game), $page['data'] ?? [])));
        reply(200, [
            'mods' => $mods,
            'index' => $index,
            'total' => (int) ($page['pagination']['totalCount'] ?? count($mods)),
        ]);

    case 'mods':
        $ids = array_values(array_unique(array_filter(array_map('intval', explode(',', (string) ($_GET['ids'] ?? ''))))));
        if (!$ids || count($ids) > 50) {
            fail(400, 'Entre 1 et 50 identifiants.');
        }
        sort($ids);
        $page = cf('POST', '/v1/mods', ['modIds' => $ids], 600);
        reply(200, ['mods' => array_values(array_filter(array_map(fn($m) => slim_mod($m, $game), $page['data'] ?? [])))]);

    case 'file':
        $mod = (int) ($_GET['mod'] ?? 0);
        if ($mod <= 0) {
            fail(400, 'Identifiant d\'add-on invalide.');
        }
        $m = slim_mod(cf('GET', '/v1/mods/' . $mod, null, 600)['data'] ?? [], $game);
        if (!$m || !$m['main_file_id']) {
            fail(404, 'Add-on WildStar introuvable.');
        }
        $f = cf('GET', '/v1/mods/' . $mod . '/files/' . $m['main_file_id'], null, 3600)['data'] ?? [];
        $sha1 = null;
        foreach ($f['hashes'] ?? [] as $h) {
            if ((int) ($h['algo'] ?? 0) === 1) {
                $sha1 = strtolower((string) $h['value']);
            }
        }
        reply(200, [
            'mod' => $m,
            'file' => [
                'id' => (int) ($f['id'] ?? 0),
                'name' => (string) ($f['displayName'] ?? ''),
                'file_name' => (string) ($f['fileName'] ?? ''),
                'size' => (int) ($f['fileLength'] ?? 0),
                'sha1' => $sha1,
                'date' => $f['fileDate'] ?? null,
                // null quand l'auteur refuse la distribution par des applications tierces.
                'download_url' => $f['downloadUrl'] ?? null,
            ],
        ]);

    default:
        fail(400, 'Action inconnue.');
}
