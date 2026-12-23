#!/bin/bash
################################################################################
#   Section : Outils reseau > Requetes HTTP avec curl
#   Description : Utilisation de curl pour les requetes HTTP : GET, POST, envoi
#                 de JSON, headers, authentification. Adapte avec verification
#                 de connectivite
#   Fichier source : 13-outils_de_ligne_de_commande_essentiels.md
################################################################################

TEMP_DIR=$(mktemp -d)
trap 'rm -rf "$TEMP_DIR"' EXIT

echo "=== REQUÊTES HTTP AVEC CURL ==="
echo ""

# Vérifier que curl est disponible
if ! command -v curl &> /dev/null; then
    echo "Erreur : curl n'est pas installé"
    exit 1
fi

# Vérifier la connectivité
echo "Vérification de la connectivité..."
if ! curl -s --max-time 5 -o /dev/null https://httpbin.org/get 2>/dev/null; then
    echo "Avertissement : Pas de connexion internet disponible"
    echo "Les exemples sont affichés mais non exécutés."
    echo ""
    echo "Commandes qui seraient exécutées :"
    echo "  curl https://httpbin.org/get"
    echo "  curl -o page.html https://example.com"
    echo "  curl -I https://httpbin.org/get"
    echo "  curl -X POST -d 'name=Jean&age=30' https://httpbin.org/post"
    echo "  curl -X POST -H 'Content-Type: application/json' -d '{\"name\":\"Jean\"}' https://httpbin.org/post"
    exit 0
fi

echo "Connectivité OK"
echo ""

echo "--- Requête GET basique ---"
echo "curl -s https://httpbin.org/get | head -5"
curl -s https://httpbin.org/get | head -5
echo "..."

echo ""
echo "--- Sauvegarder dans un fichier ---"
curl -s -o "$TEMP_DIR/page.html" https://example.com
echo "Page téléchargée : $(wc -c < "$TEMP_DIR/page.html") octets"

echo ""
echo "--- Afficher les en-têtes HTTP ---"
curl -sI https://httpbin.org/get | head -5

echo ""
echo "--- Requête POST avec données ---"
echo "curl -s -X POST -d 'name=Jean&age=30' https://httpbin.org/post"
curl -s -X POST -d "name=Jean&age=30" https://httpbin.org/post | head -10
echo "..."

echo ""
echo "--- Envoi de JSON ---"
echo 'curl -s -X POST -H "Content-Type: application/json" -d '"'"'{"name":"Jean","age":30}'"'"' https://httpbin.org/post'
curl -s -X POST \
    -H "Content-Type: application/json" \
    -d '{"name":"Jean","age":30}' \
    https://httpbin.org/post | head -15
echo "..."
